//! Unit and headless integration tests for `iney-plugins`: TOML/skin/icon parsing, sandboxed
//! Rhai scripting, runtime `.iney` templates + widget overrides, dynamic locale packs, live
//! stdio JSON-RPC LSP client, and `PluginManager` install/reload/uninstall lifecycle.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use iney_core::{HeadlessApp, col};
use iney_i18n::{Catalog, I18n};
use iney_math::Color;
use iney_reactive::reset_runtime;
use iney_ui::{ButtonSize, ButtonVariant, Icon, SurfaceRole, Theme, ThemeTokens, button, icon};

use crate::manifest::{PluginCategory, PluginManifest, parse_icons_toml, parse_skin_toml};
use crate::runtime_iney::{ActionDispatcher, RuntimeTemplate};
#[cfg(feature = "rhai-script")]
use crate::script::{RhaiScript, ScriptContext};
use crate::value::{PluginStateStore, PluginValue};
use crate::{PluginManager, StarterTemplate};

static SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        let n = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "iney_plugins_test_{tag}_{}_{n}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("mkdir temp");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn parses_manifest_liquid_glass_skin_and_svg_icon_pack() {
    let manifest_toml = r#"
[plugin]
id = "liquid-glass"
name = "Liquid Glass"
version = "1.0.0"
author = "Iney"
description = "Frosted glass surfaces with Dual-Kawase blur."
category = "theme"
icon = "Sun"
skin = "skin.toml"
script = "init.rhai"
default_enabled = false

[permissions]
ui_override = true

[[settings]]
key = "blur_radius"
label = "Blur Radius"
type = "number"
min = 8.0
max = 40.0
step = 2.0
default = 24.0

[[widget_overrides]]
slot = "badge"
template = "widgets/glass_badge.iney"
"#;
    let m = PluginManifest::parse(manifest_toml).expect("parse manifest");
    assert_eq!(m.id, "liquid-glass");
    assert_eq!(m.category, PluginCategory::Theme);
    assert!(m.permissions.ui_override);
    assert_eq!(m.settings.len(), 1);
    assert_eq!(m.widget_overrides.len(), 1);
    assert_eq!(m.capability_badges(), vec!["Skin", "Widgets", "Rhai"]);

    let skin_toml = r##"
[skin]
id = "liquid-glass"
name = "Liquid Glass"

[tokens.dark]
bg = "#0E121D"
accent = "oklch(0.74, 0.16, 235.0)"
radius_md = 12.0

[surfaces.dark.modal]
backdrop_blur = 26.0
backdrop_tint = "rgba(30, 44, 72, 0.42)"
gradient_top = "rgba(62, 82, 122, 0.80)"
gradient_bottom = "rgba(24, 34, 54, 0.82)"
border_width = 1.25
border_color = "rgba(220, 240, 255, 0.34)"
radius = 18.0
"##;
    let skin = parse_skin_toml("liquid-glass", "Liquid Glass", skin_toml).expect("parse skin");
    assert!(skin.tokens_dark.bg.is_some());
    let modal = skin
        .surface_for(iney_platform::ColorScheme::Dark, SurfaceRole::Modal)
        .expect("dark modal recipe");
    assert!((modal.backdrop_blur - 26.0).abs() < 0.01);
    assert_eq!(modal.radius, Some(18.0));

    let icons_toml = r#"
[pack]
name = "Phosphor Minimal"
view_box = 24.0
stroke_width = 1.8

[icons]
Folder = "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"

[extensions]
rs = "M12 3L21 8v8l-9 5-9-5V8Z"
"#;
    let reg = parse_icons_toml("Phosphor", icons_toml).expect("parse icons");
    assert!(reg.resolve_icon(Icon::Folder).is_some());
    assert!(reg.resolve_file("main.rs").is_some());
    assert!(reg.resolve_file("unknown.xyz").is_none());
}

#[cfg(feature = "rhai-script")]
#[test]
fn sandboxed_rhai_runs_hooks_and_blocks_infinite_loops() {
    let script = RhaiScript::compile(
        r#"
fn on_load(ctx) {
    state_set("greeting", "Hello from " + ctx.plugin_id);
}

fn on_before_save(text, path, ctx) {
    if setting_get("add_header") == true && !text.starts_with("// ") {
        return "// header\n" + text;
    }
    text
}

fn on_action(action, arg, ctx) {
    if action == "bump" {
        let cur = state_get("count");
        let n = if type_of(cur) == "i64" { cur + 1 } else { 1 };
        state_set("count", n);
        toast_info("Bumped to " + n);
    }
}
"#,
    )
    .expect("compile rhai");

    let mut ctx = ScriptContext {
        plugin_id: String::from("demo"),
        ..ScriptContext::default()
    };
    ctx.settings
        .insert(String::from("add_header"), PluginValue::Bool(true));

    let load_eff = script.call_on_load(&ctx).expect("on_load");
    assert_eq!(
        load_eff.state_updates,
        vec![(
            String::from("greeting"),
            PluginValue::Str(String::from("Hello from demo"))
        )]
    );

    let (saved, _) = script
        .call_on_before_save("fn main() {}", "main.rs", &ctx)
        .expect("on_before_save");
    assert_eq!(saved.as_deref(), Some("// header\nfn main() {}"));

    let act_eff = script.call_action("bump", "", &ctx).expect("on_action");
    assert_eq!(act_eff.state_updates[0].1, PluginValue::Int(1));
    assert_eq!(act_eff.toasts.len(), 1);

    // Sandbox operation limit must terminate runaway infinite loops cleanly without hanging!
    let evil = RhaiScript::compile("fn on_load(ctx) { loop {} }").expect("compile loop");
    let err = evil
        .call_on_load(&ctx)
        .expect_err("infinite loop must trip sandbox operation cap");
    assert!(err.contains("operations") || err.contains("Rhai"));
}

#[test]
fn runtime_iney_mounts_native_reactive_views_and_dispatches_actions() {
    reset_runtime();
    iney_core::reset_animations();

    let tpl = RuntimeTemplate::parse(
        r#"
col(w_full, p = 10px, gap = 6px)
    text(@state.title, size = 14px, bold, color = $accent)
    @for item in state.items
        row(w_full, px = 8px, py = 4px, rounded = 6px, hover_bg = $surface_hover, @click = "open(item.id)")
            text(item.label, size = 12px, color = $text)
    empty
        text("Nothing yet", size = 12px, muted)
    button("Refresh", variant = primary, @click = "refresh")
"#,
    )
    .expect("parse runtime .iney");

    let store = PluginStateStore::new();
    store.set("title", PluginValue::Str(String::from("Live Tasks")));
    let mut item_map = BTreeMap::new();
    item_map.insert(String::from("id"), PluginValue::Str(String::from("task-1")));
    item_map.insert(
        String::from("label"),
        PluginValue::Str(String::from("Ship plugin manager")),
    );
    store.set("items", PluginValue::List(vec![PluginValue::Map(item_map)]));

    let clicked: Rc<RefCell<Vec<(String, String)>>> = Rc::new(RefCell::new(Vec::new()));
    let clicked_cb = Rc::clone(&clicked);
    let disp: ActionDispatcher = Rc::new(move |a, arg| {
        clicked_cb.borrow_mut().push((a.to_owned(), arg.to_owned()));
    });

    let theme = Theme::new(ThemeTokens::dark(false));
    let store_view = store.clone();
    let mut app = HeadlessApp::new(400, 320, 1.0, Color::BLACK, move |_, _| {
        tpl.mount(theme, &store_view, &disp, &BTreeMap::new())
    });
    app.render_frame().expect("frame 0");

    // Click Refresh button and verify action dispatched!
    let refresh_pt = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.label() == Some("Refresh"))
        .map(|(id, _)| app.scene().node_rect(id).center())
        .expect("Refresh button");
    app.click(refresh_pt);
    assert_eq!(
        *clicked.borrow(),
        vec![(String::from("refresh"), String::new())]
    );

    // Updating state signal reactively updates mounted text without re-parsing template!
    store.set("title", PluginValue::Str(String::from("Updated Tasks")));
    app.render_frame().expect("frame 1");
    assert!(app.scene().iter_nodes().any(|(_, n)| {
        matches!(&n.content, iney_core::scene::NodeContent::Text(t) if t.text == "Updated Tasks")
    }));
}

#[test]
fn plugin_manager_hot_swaps_skin_icons_locales_widgets_install_and_uninstall() {
    reset_runtime();
    iney_core::reset_animations();

    let bundled = TempDir::new("bundled");
    let user = TempDir::new("user");
    let external = TempDir::new("external");

    // 1. Create a bundled Liquid Glass + Widget Override + Locale Pack plugin on disk.
    let glass_dir = bundled.path.join("liquid-glass");
    fs::create_dir_all(glass_dir.join("widgets")).expect("mkdir widgets");
    fs::create_dir_all(glass_dir.join("locales")).expect("mkdir locales");
    fs::write(
        glass_dir.join("plugin.toml"),
        r#"
[plugin]
id = "liquid-glass"
name = "Liquid Glass"
version = "1.0.0"
category = "theme"
skin = "skin.toml"
icons = "icons.toml"
default_enabled = false

[[locales]]
locale = "de"
label = "Deutsch"
file = "locales/de.json"

[[widget_overrides]]
slot = "button"
template = "widgets/glass_btn.iney"
"#,
    )
    .expect("write plugin.toml");
    fs::write(
        glass_dir.join("skin.toml"),
        r#"
[skin]
id = "liquid-glass"
name = "Liquid Glass"

[surfaces.dark.button_primary]
backdrop_blur = 16.0
radius = 14.0
"#,
    )
    .expect("write skin.toml");
    fs::write(
        glass_dir.join("icons.toml"),
        "[pack]\nname = \"Glass Icons\"\n[icons]\nFolder = \"M3 6h18v12H3Z\"\n",
    )
    .expect("write icons.toml");
    fs::write(
        glass_dir.join("locales/de.json"),
        "{\"settings\": {\"title\": \"Einstellungen\"}}",
    )
    .expect("write de.json");
    fs::write(
        glass_dir.join("widgets/glass_btn.iney"),
        "row(gap = 4px, align = center)\n    text(@props.label, size = 13px, bold, color = $accent_fg)\n",
    )
    .expect("write glass_btn.iney");

    // 2. Boot headless UI with Theme + I18n attached to PluginManager!
    let mut cat = Catalog::new("en");
    cat.add_json_str("en", None, "{\"settings\": {\"title\": \"Settings\"}}")
        .expect("en json");
    let i18n = I18n::new(cat);
    let theme = Theme::new(ThemeTokens::dark(false));
    let mgr = PluginManager::new(Some(user.path.clone()), Some(bundled.path.clone()));
    mgr.attach_host(theme, Some(i18n.clone()));
    mgr.reload_all();

    let mut app = HeadlessApp::new(400, 260, 1.0, Color::BLACK, move |_, _| {
        iney_reactive::provide_context(theme);
        col()
            .w_full()
            .h_full()
            .p(12.0)
            .gap(8.0)
            .child(button(
                theme,
                "Save",
                ButtonVariant::Primary,
                ButtonSize::Md,
                || {},
            ))
            .child(icon(theme, Icon::Folder, 16.0))
    });
    app.render_frame().expect("before enable");
    assert!(theme.skin().is_none());
    assert!(!i18n.available_locales().iter().any(|l| l.as_str() == "de"));

    // Enable Liquid Glass -> skin, icon pack, widget override, AND Deutsch locale all activate live!
    mgr.set_enabled("liquid-glass", true).expect("enable glass");
    app.render_frame().expect("after enable");
    assert!(theme.skin().is_some());
    assert!(theme.icons_untracked().resolve_icon(Icon::Folder).is_some());
    assert!(theme.widgets_signal().get_untracked().has("button"));
    assert!(i18n.available_locales().iter().any(|l| l.as_str() == "de"));
    i18n.set_locale("de");
    assert_eq!(i18n.t("settings.title"), "Einstellungen");

    // Disable Liquid Glass -> cleanly unloads skin, icons, widget override, AND Deutsch locale!
    mgr.set_enabled("liquid-glass", false)
        .expect("disable glass");
    app.render_frame().expect("after disable");
    assert!(theme.skin().is_none());
    assert!(theme.icons_untracked().is_empty());
    assert!(!i18n.available_locales().iter().any(|l| l.as_str() == "de"));
    assert_eq!(i18n.t("settings.title"), "Settings");

    // 3. Install an external user plugin from folder, scaffold another, and uninstall cleanly!
    let ext_plugin = external.path.join("my-ext");
    fs::create_dir_all(&ext_plugin).expect("mkdir ext");
    fs::write(
        ext_plugin.join("plugin.toml"),
        "[plugin]\nid = \"my-ext\"\nname = \"My Ext\"\nversion = \"0.2.0\"\n",
    )
    .expect("write ext toml");
    let installed_id = mgr.install_from_dir(&ext_plugin).expect("install ext");
    assert_eq!(installed_id, "my-ext");
    assert!(mgr.plugins().iter().any(|p| p.manifest.id == "my-ext"));

    let scaffold_dir = mgr
        .scaffold_starter_plugin("my-counter", "My Counter", StarterTemplate::RhaiPanel)
        .expect("scaffold starter");
    assert!(scaffold_dir.join("init.rhai").is_file());
    assert!(mgr.plugins().iter().any(|p| p.manifest.id == "my-counter"));

    mgr.uninstall("my-ext").expect("uninstall user plugin");
    assert!(!mgr.plugins().iter().any(|p| p.manifest.id == "my-ext"));
}

#[cfg(all(feature = "lsp", target_os = "linux"))]
#[test]
fn native_stdio_lsp_client_roundtrips_initialize_diagnostics_and_hover() {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::lsp_client::{LspClient, LspStatus};
    use crate::manifest::LspServerSpec;

    let tmp = TempDir::new("stdio_lsp");
    let script_path = tmp.path.join("mock_lsp.py");
    let sample_file = tmp.path.join("hello.rs");
    fs::write(&sample_file, "fn main() {}\n").expect("write hello.rs");

    // Tiny standards-compliant JSON-RPC 2.0 mock LSP speaking Content-Length over stdio.
    fs::write(
        &script_path,
        r#"#!/usr/bin/env python3
import sys, json

def read_msg():
    headers = {}
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b'\r\n', b'\n'):
            break
        k, v = line.decode('utf-8').split(':', 1)
        headers[k.strip().lower()] = v.strip()
    n = int(headers.get('content-length', '0'))
    body = sys.stdin.buffer.read(n)
    return json.loads(body.decode('utf-8'))

def send_msg(obj):
    data = json.dumps(obj).encode('utf-8')
    sys.stdout.buffer.write(f"Content-Length: {len(data)}\r\n\r\n".encode('ascii') + data)
    sys.stdout.buffer.flush()

while True:
    msg = read_msg()
    if msg is None:
        break
    m = msg.get('method')
    if m == 'initialize':
        send_msg({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'capabilities': {'hoverProvider': True}, 'serverInfo': {'name': 'mock-lsp'}}})
    elif m == 'textDocument/didOpen':
        uri = msg['params']['textDocument']['uri']
        send_msg({'jsonrpc': '2.0', 'method': 'textDocument/publishDiagnostics', 'params': {'uri': uri, 'diagnostics': [{'range': {'start': {'line': 0, 'character': 3}, 'end': {'line': 0, 'character': 7}}, 'severity': 2, 'source': 'mock-lsp', 'message': 'unused fn main'}]}})
    elif m == 'textDocument/hover':
        send_msg({'jsonrpc': '2.0', 'id': msg['id'], 'result': {'contents': {'kind': 'markdown', 'value': 'fn main() -> ()'}}})
    elif m == 'shutdown':
        send_msg({'jsonrpc': '2.0', 'id': msg['id'], 'result': None})
    elif m == 'exit':
        break
"#,
    )
    .expect("write mock_lsp.py");

    let spec = LspServerSpec {
        id: String::from("mock-rust"),
        command: String::from("python3"),
        args: vec![script_path.to_string_lossy().into_owned()],
        language_ids: vec![String::from("rust")],
        extensions: vec![String::from("rs")],
        root_markers: vec![],
    };

    let client = LspClient::spawn(spec, Some(&tmp.path), None, None).expect("spawn mock lsp");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !matches!(client.status(), LspStatus::Ready { .. }) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        client.status(),
        LspStatus::Ready {
            server_name: String::from("mock-lsp")
        }
    );

    client
        .did_open(&sample_file, "rust", 1, "fn main() {}\n")
        .expect("did_open");
    let deadline2 = Instant::now() + Duration::from_secs(3);
    while client.diagnostics_for(&sample_file).is_empty() && Instant::now() < deadline2 {
        std::thread::sleep(Duration::from_millis(10));
    }
    let diags = client.diagnostics_for(&sample_file);
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0].message, "unused fn main");
    assert_eq!(diags[0].severity, 2);

    let hover_slot: Arc<std::sync::Mutex<Option<String>>> = Arc::new(std::sync::Mutex::new(None));
    let h_cb = Arc::clone(&hover_slot);
    client
        .request_hover(&sample_file, 0, 4, move |txt| {
            if let Ok(mut g) = h_cb.lock() {
                *g = txt;
            }
        })
        .expect("request_hover");
    let deadline3 = Instant::now() + Duration::from_secs(3);
    while hover_slot.lock().expect("lock").is_none() && Instant::now() < deadline3 {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        hover_slot.lock().expect("lock").as_deref(),
        Some("fn main() -> ()")
    );
    client.shutdown();
}

#[test]
fn uninstall_from_transient_child_scope_does_not_dispose_surviving_plugin_signals() {
    use iney_reactive::{create_scope, dispose_scope, reset_runtime};

    reset_runtime();
    let bundled = TempDir::new("scope_uninstall_bundled");
    let user = TempDir::new("scope_uninstall_user");

    let bundled_dir = bundled.path.join("liquid-glass");
    fs::create_dir_all(&bundled_dir).expect("mkdir bundled");
    fs::write(
        bundled_dir.join("plugin.toml"),
        r#"[plugin]
id = "liquid-glass"
name = "Liquid Glass"
version = "1.0.0"
default_enabled = false
script = "init.rhai"

[[settings]]
key = "blur_intensity"
label = "Blur"
kind = "choice"
default = "Balanced"
options = ["Subtle", "Balanced", "Strong"]
"#,
    )
    .expect("write bundled toml");
    fs::write(
        bundled_dir.join("init.rhai"),
        r#"fn on_load(ctx) { state_set("pill", "Glass · " + setting_get("blur_intensity")); }"#,
    )
    .expect("write bundled rhai");

    let custom_dir = user.path.join("my-custom");
    fs::create_dir_all(&custom_dir).expect("mkdir custom");
    fs::write(
        custom_dir.join("plugin.toml"),
        "[plugin]\nid = \"my-custom\"\nname = \"My Custom\"\nversion = \"0.1.0\"\n",
    )
    .expect("write custom toml");

    let mgr = PluginManager::new(Some(user.path.clone()), Some(bundled.path.clone()));
    mgr.reload_all();
    assert_eq!(mgr.plugins().len(), 2);

    // 1. Uninstall custom plugin from inside a transient UI scope (simulating Uninstall button click
    //    inside `dynamic_view`), then immediately dispose that transient scope (simulating `ReplaceChildren`).
    let (uninstall_scope, ()) = create_scope(|_| {
        mgr.uninstall("my-custom").expect("uninstall custom");
    });
    dispose_scope(uninstall_scope);

    // Surviving plugin signals (`enabled`, `settings`, `state`) MUST remain alive!
    let list = mgr.plugins();
    assert_eq!(list.len(), 1);
    assert!(!list[0].enabled.get_untracked());
    let blur_sig = mgr
        .setting_signal("liquid-glass", "blur_intensity")
        .expect("blur setting signal");
    assert_eq!(blur_sig.get_untracked().as_str(), Some("Balanced"));

    // 2. Enable `liquid-glass` (which lazily allocates state key "pill" in `on_load`) from a
    //    transient UI scope, dispose that scope, then disable and re-enable from another transient scope.
    let (enable_scope, ()) = create_scope(|_| {
        mgr.set_enabled("liquid-glass", true)
            .expect("enable glass from transient scope");
    });
    dispose_scope(enable_scope);

    let (disable_scope, ()) = create_scope(|_| {
        mgr.set_enabled("liquid-glass", false)
            .expect("disable glass after scope disposal");
    });
    dispose_scope(disable_scope);

    let (reenable_scope, ()) = create_scope(|_| {
        mgr.set_enabled("liquid-glass", true)
            .expect("re-enable glass");
    });
    dispose_scope(reenable_scope);

    let plugin = mgr
        .plugins()
        .into_iter()
        .find(|p| p.manifest.id == "liquid-glass")
        .expect("liquid-glass present");
    assert!(plugin.enabled.get_untracked());
    #[cfg(feature = "rhai-script")]
    assert_eq!(
        plugin.state.get_untracked("pill").as_str(),
        Some("Glass · Balanced")
    );
}

#[cfg(all(feature = "lsp", target_os = "linux"))]
#[test]
#[ignore = "requires system rust-analyzer and iney-lsp binaries"]
fn live_real_lsp_servers_completion_and_hover_smoke() {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use crate::lsp_client::{LspClient, LspCompletionItem, LspStatus};
    use crate::manifest::LspServerSpec;

    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace root")
        .to_path_buf();

    // 1. Test real `iney-lsp` on an actual `.iney` template!
    let iney_file = repo_root.join("examples/code-editor/ui/status_bar.iney");
    let iney_text = fs::read_to_string(&iney_file).expect("read status_bar.iney");
    let iney_spec = LspServerSpec {
        id: String::from("iney-lsp"),
        command: String::from("iney-lsp"),
        args: vec![],
        language_ids: vec![String::from("iney")],
        extensions: vec![String::from("iney")],
        root_markers: vec![String::from("Cargo.toml")],
    };
    let iney_client =
        LspClient::spawn(iney_spec, Some(&repo_root), None, None).expect("spawn iney-lsp");
    // Send didOpen immediately while Starting (tests pre-init queue against real server!)
    iney_client
        .did_open(&iney_file, "iney", 1, &iney_text)
        .expect("iney did_open");

    let deadline = Instant::now() + Duration::from_secs(5);
    while !matches!(iney_client.status(), LspStatus::Ready { .. }) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    eprintln!("iney-lsp status: {:?}", iney_client.status());
    assert!(matches!(iney_client.status(), LspStatus::Ready { .. }));

    let iney_items: Arc<Mutex<Option<Vec<LspCompletionItem>>>> = Arc::new(Mutex::new(None));
    let cb = Arc::clone(&iney_items);
    iney_client
        .request_completion(&iney_file, 1, 2, move |items| {
            *cb.lock().expect("lock") = Some(items);
        })
        .expect("iney completion");
    let deadline = Instant::now() + Duration::from_secs(5);
    while iney_items.lock().expect("lock").is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let got_iney = iney_items
        .lock()
        .expect("lock")
        .take()
        .expect("iney-lsp completion response");
    eprintln!(
        "iney-lsp completions count = {}, sample = {:?}",
        got_iney.len(),
        got_iney
            .iter()
            .take(5)
            .map(|i| &i.label)
            .collect::<Vec<_>>()
    );
    assert!(
        !got_iney.is_empty(),
        "real iney-lsp must return non-empty completions"
    );
    iney_client.shutdown();

    // 2. Test real `rust-analyzer` on `examples/code-editor/src/main.rs`!
    let rs_file = repo_root.join("examples/code-editor/src/main.rs");
    let rs_text = fs::read_to_string(&rs_file).expect("read main.rs");
    let ra_spec = LspServerSpec {
        id: String::from("rust-analyzer"),
        command: String::from("rust-analyzer"),
        args: vec![],
        language_ids: vec![String::from("rust")],
        extensions: vec![String::from("rs")],
        root_markers: vec![String::from("Cargo.toml")],
    };
    let ra_client =
        LspClient::spawn(ra_spec, Some(&repo_root), None, None).expect("spawn rust-analyzer");
    ra_client
        .did_open(&rs_file, "rust", 1, &rs_text)
        .expect("ra did_open");

    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(ra_client.status(), LspStatus::Ready { .. }) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    eprintln!(
        "rust-analyzer status: {:?}, triggers: {:?}",
        ra_client.status(),
        ra_client.trigger_characters()
    );
    assert!(matches!(ra_client.status(), LspStatus::Ready { .. }));

    // Find `ws.attach_runtime_plugins` line and request completion right after `ws.`!
    let (target_line, target_col) = rs_text
        .lines()
        .enumerate()
        .find_map(|(ln, line)| line.find("ws.attach_runtime_plugins").map(|c| (ln, c + 3)))
        .expect("find ws.attach_runtime_plugins");

    // Wait briefly for rust-analyzer workspace indexing, retrying completion up to 15s.
    let start = Instant::now();
    let mut got_ra = Vec::new();
    while start.elapsed() < Duration::from_secs(15) {
        let slot: Arc<Mutex<Option<Vec<LspCompletionItem>>>> = Arc::new(Mutex::new(None));
        let cb = Arc::clone(&slot);
        ra_client
            .request_completion(&rs_file, target_line, target_col, move |items| {
                *cb.lock().expect("lock") = Some(items);
            })
            .expect("ra completion");
        let w = Instant::now() + Duration::from_secs(5);
        while slot.lock().expect("lock").is_none() && Instant::now() < w {
            std::thread::sleep(Duration::from_millis(30));
        }
        if let Some(items) = slot.lock().expect("lock").take()
            && items
                .iter()
                .any(|i| i.label.contains("attach_runtime_plugins"))
        {
            got_ra = items;
            break;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    eprintln!(
        "rust-analyzer completions count = {}, sample = {:?}",
        got_ra.len(),
        got_ra.iter().take(6).map(|i| &i.label).collect::<Vec<_>>()
    );
    assert!(
        got_ra
            .iter()
            .any(|i| i.label.contains("attach_runtime_plugins")),
        "real rust-analyzer must return `attach_runtime_plugins` completion for `ws.`"
    );

    // Also verify real hover & go-to-definition from rust-analyzer!
    let hover_slot: Arc<Mutex<Option<Option<String>>>> = Arc::new(Mutex::new(None));
    let hcb = Arc::clone(&hover_slot);
    ra_client
        .request_hover(&rs_file, target_line, target_col + 2, move |h| {
            *hcb.lock().expect("lock") = Some(h);
        })
        .expect("ra hover");
    let w = Instant::now() + Duration::from_secs(5);
    while hover_slot.lock().expect("lock").is_none() && Instant::now() < w {
        std::thread::sleep(Duration::from_millis(20));
    }
    let hov = hover_slot.lock().expect("lock").take().flatten();
    eprintln!("rust-analyzer hover = {hov:?}");
    assert!(
        hov.as_deref()
            .is_some_and(|s| s.contains("attach_runtime_plugins")),
        "real rust-analyzer hover must describe attach_runtime_plugins"
    );

    let def_slot: Arc<Mutex<Option<Vec<crate::lsp_client::LspLocation>>>> =
        Arc::new(Mutex::new(None));
    let dcb = Arc::clone(&def_slot);
    ra_client
        .request_definition(&rs_file, target_line, target_col + 2, move |locs| {
            *dcb.lock().expect("lock") = Some(locs);
        })
        .expect("ra definition");
    let w = Instant::now() + Duration::from_secs(5);
    while def_slot.lock().expect("lock").is_none() && Instant::now() < w {
        std::thread::sleep(Duration::from_millis(20));
    }
    let defs = def_slot.lock().expect("lock").take().unwrap_or_default();
    eprintln!("rust-analyzer definition = {defs:?}");
    assert!(
        defs.iter().any(|l| l.path.ends_with("workspace.rs")),
        "real rust-analyzer definition must jump to workspace.rs"
    );

    ra_client.shutdown();
}
