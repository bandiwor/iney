# Iney

**Iney** is a standalone, native-first GUI framework in Rust for building fast, lightweight, cross-platform native applications — from compact utilities to full-featured IDEs, code editors, messengers, and multimedia studios.

No WebView, no JavaScript runtime, no Virtual DOM, and zero overhead for unused subsystems.

- **Native First** — direct OS platform APIs (pure-Rust Wayland wire protocol, raw Win32 FFI, plus macOS and Android backend foundations), custom Vulkan 1.3+ GPU rendering (SDF primitives, Dual-Kawase backdrop blur, DMA-BUF) with deterministic CPU fallback (`wl_shm`), and native text shaping (Parley + Swash, BiDi, emoji, IME).
- **Zero Work When Idle** — event-driven `io_uring` / `epoll` reactor (and Win32 `MsgWaitForMultipleObjectsEx`) with no polling loops or wasted redraws; **0.0% idle CPU**, and spring animations automatically sleep once settled.
- **Pay Only for What You Use** — granular Cargo features ensure minimal apps never compile `rustls`, `rusqlite`, `rhai`, or `symphonia`, and custom UIs built without `iney-ui` pay zero bytes for built-in widgets.
- **Fine-Grained Reactivity** — signals, memos, effects, async resources/actions, and Scoped Context DI mutate only affected properties of flat-arena scene nodes (`SceneNode` = 192 B, `NodePatch`) without rebuilding or diffing the UI tree.
- **Compile-Time First & Native Tooling** — Sass-style indented `.iney` UI DSL (`ui!`, `include_ui!`, `#[component]`, `include_locales!`) validates templates, ICU plurals, and translations at `cargo check` time with **zero external dependencies**, backed by a standalone zero-dependency LSP server (`iney-lsp`) and `iney` CLI.
- **Full Desktop Ecosystem** — opt-in bundled SQLite with WAL pooling and reactive live queries (`iney-db`), a pure-Rust runtime plugin system (`iney-plugins`) with sandboxed Rhai scripts, hot-swappable `UiSkin` themes (including Liquid Glass), SVG icon packs, dynamic locales, and a non-blocking stdio LSP client.

Read more about the design principles in [PHILOSOPHY.md](PHILOSOPHY.md).

---

## Four Progressive Layers — One Engine

Every layer compiles down to the exact same flat scene graph (`Scene` + `NodePatch` + `DisplayList`). You can drop down a layer locally — for a single widget, screen, or subsystem — without rewriting your application.

### Layer 1 · Quick Start (`.iney` + JSON i18n + Router + `Shell::desktop()`)

Add `iney` with default features, author screens in `.iney`, and keep translations in standard JSON files:

```toml
[dependencies]
iney = "0.1"
```

```rust
use iney::prelude::*;

fn main() -> iney::Result<()> {
    App::new("dev.example.notes")
        .title("Notes")
        .size(960.0, 640.0)
        .theme(ThemeMode::System) // auto-syncs OS Dark/Light, HighContrast, ReducedMotion
        .catalog(include_locales!("locales/", default = "en-US")) // JSON/ICU validated at cargo check
        .storage_auto() // XDG AppDirs + atomic JSON KvStore + auto-flush on exit
        .routes(|r| {
            r.transition(TransitionKind::SlideFade)
                .persist_history("nav.history")
                .screen("home", "/", || include_ui!("ui/home.iney"))
                .screen("settings", "/settings", || include_ui!("ui/settings.iney"))
                .fallback("home")
        })
        .shell(Shell::desktop()) // adaptive CSD/SSD titlebar + theme background + toast layer
        .run()
}
```

```sass
// ui/home.iney
col(w = 100%, padding = 16px, gap = 12px)
    card(title = @t("home.title"), gap = 10px)
        text(@t("notes.count", n = count.get()), font_size = 14px)
        row(gap = 8px)
            button(@t("actions.settings"), variant = primary, @nav = "/settings")
            button(@t("actions.notify"), variant = secondary, @click = toasts.success("Saved!"))
```

### Layer 2 · Flexible Application Architecture

When you need custom root layouts, DI services, typed routing, persistence, or an external async executor (such as Tokio or Smol):

- `.provide(MyService::new())` / `.provide_with(|ctx| ...)` -> `use_context::<MyService>()` from any view;
- `.run_view(|ctx: &AppContext| ...)` + `ctx.take_outlet()` to embed an animated router inside any custom shell;
- `TypedRouter<AppRoute>`, synchronous and asynchronous route guards, and `DeepLinkPolicy` allowlists;
- `persisted_signal(&store, "key", default)`, `KvStore` schema migrations (JSON or binary `INYS`), bounded LRU `DiskCache`, and `iney-db` SQLite with WAL pooling & reactive queries;
- `create_resource`, `create_async_action`, `.executor(...)`, `.on_start(...)`, and `.on_shutdown(...)` lifecycle hooks.

### Layer 3 · Custom UI & Design System (Without `iney-ui`)

Disable default features and keep only the core engine (plus `dsl` if desired):

```toml
[dependencies]
iney = { version = "0.1", default-features = false, features = ["dsl"] }
```

Provide your own design tokens via `provide_context` and build static components with `#[component]` (named props, `#[prop(default)]`, named `slot <name>`, and `children: Vec<View>`) on top of `iney::core` primitives and style-agnostic headless controllers (`FieldValidation` `:user-invalid`, `RovingNav`, `Disclosure`, `SelectionState`):

```rust
use iney::prelude::*;

#[component]
pub fn SurfacePanel(
    title: impl Into<String>,
    #[prop(default = 12.0_f32)] radius: f32,
    header: Option<View>,
    children: Vec<View>,
) -> View {
    let brand = use_context::<BrandTheme>();
    let heading = title.into();
    let mut root = ui! {
        col(w = 100%, padding = 14px, gap = 10px, rounded = radius, bg = @brand.get().surface)
            text(heading, font_size = 15px, font_weight = 700, color = @brand.get().ink)
    };
    if let Some(h) = header { root = root.child(h); }
    for child in children { root = root.child(child); }
    root
}
```

See [`examples/custom-ui`](examples/custom-ui) for a complete standalone example.

### Layer 4 · Engine / Pro / AAA

Direct, unwrapped access to every low-level subsystem — freely composable on the same screen alongside `.iney` views:

- `iney::core` (`Scene`, `NodePatch`, `PatchQueue`, `virtual_list` handling 100,000+ rows in O(visible) memory, top-layer `modal_dialog`, anchor-positioned `popover`);
- `iney::render` (`VulkanRenderer`, `CpuRenderer`, `DisplayList`, SDF primitives, Dual-Kawase blur, batched glyph atlas upload, hardware GPU timestamp profiling);
- `iney::text` (`TextEngine`, `ShapedText`, `RichText`, bounded Markdown parser, `CodeDocument` editing engine);
- `iney::runtime` (`io_uring` / `epoll` `Reactor`, `LocalExecutor`, timers, `CancelHandle`);
- `iney::db` (bundled SQLite WAL pool, FTS5, migrations), `iney::plugins` (Rhai scripts, `UiSkin`, SVG icon packs, stdio LSP client), `iney::net` (HTTP/1.1 streaming, TLS 1.3 `rustls`, RFC 6455 WebSocket), `iney::audio` (`PipeWire`, wait-free SPSC ringbuffer, DSP, `symphonia`), and `iney::video` (BT.709 NV12 -> RGBA8, `AvSyncClock`).

---

## Cargo Features & Binary Sizes (*Pay Only for What You Use*)

| Feature | Default | Enables |
|---|:---:|---|
| *(core)* | always | `iney-core`, `iney-reactive`, `iney-runtime`, `iney-platform`, `iney-render`, `iney-text`, `iney-math` |
| `ui` | yes | `iney-ui` (WCAG AA OKLCH themes, `UiSkin`, widgets, titlebar, dialogs, `data_table`, `tree_view`, `resizable_split`, `command_palette`, `code_editor` with modal Vim & LSP popups, `file_dialog`) |
| `dsl` | yes | `iney-dsl` (`ui!`, `include_ui!`, `#[component]`, `include_locales!`) — zero external dependencies |
| `router` | yes | `iney-router` (`:id`/`*` route matching, deep-link policy, sync/async guards, spring transitions) |
| `i18n` | yes | `iney-i18n` (JSON/KV catalogs, Unicode CLDR plurals, formatters, RTL, translation auditing) |
| `storage` | yes | `iney-storage` (XDG `AppDirs`, atomic `KvStore`, LRU `DiskCache`, `persisted_signal`) |
| `db` | no | `iney-db` (bundled SQLite with WAL reader/writer pooling, migrations, query builder, FTS5, async & reactive live queries) |
| `plugins` | no | `iney-plugins` (sandboxed Rhai scripting, `UiSkin` themes, SVG `IconRegistry` packs, dynamic locale packs, runtime `.iney` overrides, native stdio LSP client, `PluginManager`) |
| `net` | no | `iney-net` (HTTP/1.1 streaming, TLS 1.3 `rustls`, RFC 6455 WebSocket) |
| `audio` | no | `iney-audio` (`PipeWire` via `dlopen`, wait-free SPSC ringbuffer, DSP, `symphonia`) |
| `video` | no | `iney-video` (BT.709 NV12 -> RGBA8, `AvSyncClock`, VA-API / `dav1d` hardware probes) |
| `media` | no | `["audio", "video"]` |
| `devtools` | no | `iney-core/devtools` inspector hooks |
| `full` | no | All optional subsystems |

**Measured stripped binary sizes (`cargo build --profile dist`, fat LTO, single CGU, Linux x86\_64):**

| Example / Profile | `iney` Features | Binary Size |
|---|---|---:|
| [`iney-custom-ui`](examples/custom-ui) | `default-features = false, features = ["dsl"]` | **3.4 MB** |
| [`iney-dsl-demo`](examples/dsl-demo) | `default` (`ui`, `dsl`, `router`, `i18n`, `storage`) | **4.4 MB** |
| [`iney-media-demo`](examples/media-demo) | `ui`, `net` (`rustls`), `media` (`symphonia`, `PipeWire`, video) | **6.7 MB** |

---

## `.iney` & `ui!` DSL Syntax

| Construct | Example | Compiles To |
|---|---|---|
| Indented hierarchy | `col` -> `row` -> `text(...)` | Direct `View::child(...)` calls |
| Units, colors, flags | `padding = (8px, 16px)`, `w = 100%`, `bg = #2563eb`, `center`, `mono`, `trim`, `muted` | Compile-time constant `f32`, `Length`, and linear `Color` |
| Sass-style theme tokens | `bg = $surface`, `color = $text_muted`, `border = (1px, $border_subtle)`, `$is_dark` | Single hoisted `use_context::<Theme>()` per file/component (zero `iney-ui` references when unused) |
| Reactive state & memos | `state hovered = false`, `signal tab = ws.tab`, `computed active = open && mode == target`, `memo x = ...` | Zero-cost `Signal` / clone-captured closure / `Memo`; direct reads and writes (`open = false`, `n += 1`) without `.get()` boilerplate |
| Two-way binding & events | `bind = ws.find_query`, `pressable(..., @click = open = false)`, `@hover(h) = hovered = h`, `@click_async = ...` | `.bind_text(...)` + `.on_text_change(...)`, `toggle()`, `.on_click(...)`, `.on_hover(...)` |
| i18n & routing | `@t("hero.title")`, `@t("tasks", n = count)`, `@nav = "/settings"`, `@nav = back` | Captures `I18n` / `Router` from context **once** outside closures |
| Control flow | `when cond`, `@for x in iter when guard` + `empty`, `@if` / `@match`, `if` / `for`, `@view expr` | `.visible_when(...)`, `.bind_children_when(...)`, `dynamic_view_eq(...)`, native Rust `if`/`for` |
| Custom components | `include_component!`, `SurfacePanel(title = "Hi")` + `slot header` + children | `Component::render(...)` with compile-time auto-capture cloning and auto-`Rc` for shared `impl Fn` props |

---

## Developer Tooling (`iney` CLI & `iney-lsp`)

Iney includes first-party tooling with zero external LSP runtime dependencies:

- **`iney` CLI** ([`crates/iney-cli`](crates/iney-cli)):
  - `iney new <name> [--template minimal|desktop-dsl|custom-ui|media]` — project scaffolding;
  - `iney i18n-audit <locales-dir> [--base en-US]` — translation completeness and placeholder checks;
  - `iney dist` — stripped distribution builds;
  - `iney lsp` — embedded `.iney` Language Server.
- **Standalone `iney-lsp`** ([`crates/iney-lsp`](crates/iney-lsp)): semantic highlighting, context-aware completion (tags, props, `$theme` tokens, `Icon` variants, custom `#[component]` symbols, `locales/*.json` keys), live diagnostics & quick-fix code actions, Markdown hover with live translation previews, inlay hints, go-to-definition, references, rename, color swatches, and folding.
- **Editor Grammar** ([`editors/iney`](editors/iney)): TextMate syntax grammar and language configuration for VS Code, Zed, Sublime Text, and JetBrains IDEs.

---

## Deterministic Headless Testing (`iney::testing`)

Any `App` configuration runs headlessly without a display server or GPU via `App::into_headless(w, h)` or `App::into_headless_view(w, h, ...)`:

```rust
let mut app = build_my_app().into_headless(960, 640)?;
app.render_frame()?;

assert!(app.audit_translations("en-US").unwrap().is_clean());
assert!(app.has_text("Notes Home"));
assert!(app.click_button("Open Settings"));
assert_eq!(app.router().unwrap().location().path, "/settings");

app.save_png("snapshot.png")?;
```

---

## Workspace Structure

| Crate | Responsibility |
|---|---|
| [`crates/iney`](crates/iney) | Multi-layer facade: `App`, `AppContext`, `Shell`, `prelude`, `testing`, hygienic re-exported macros |
| [`crates/iney-core`](crates/iney-core) | Flat arena scene (`SceneNode` = 192 B), layout (Flex/Grid/Stack/ContainerQuery), TopLayer/Anchor, `VirtualList`, headless primitives, `Component`, spring animations |
| [`crates/iney-reactive`](crates/iney-reactive) | `Signal`, `ReadSignal`, `Memo`, `Effect`, `Scope`, `Resource`, `AsyncAction`, Scoped Context DI |
| [`crates/iney-render`](crates/iney-render) | Vulkan 1.3+ (SDF, gradients, shadows, Dual-Kawase blur, GPU timestamps, batched atlas upload, DMA-BUF) + `CpuRenderer` |
| [`crates/iney-text`](crates/iney-text) | Parley + Swash shaping, `O(log L)` BiDi hit-testing, emoji, `RichText`, bounded Markdown, `CodeDocument` editing |
| [`crates/iney-ui`](crates/iney-ui) | WCAG AA OKLCH themes, `UiSkin`, CSD/SSD titlebar, forms, dialogs, `data_table`, `tree_view`, `resizable_split`, `context_menu`, `command_palette`, `file_dialog`, `code_editor` (Vim mode, LSP snippets, autocomplete/hover popups) |
| [`crates/iney-dsl`](crates/iney-dsl) | Zero-dependency proc-macro compiler for `.iney` / `ui!`, `#[component]`, and compile-time `include_locales!` |
| [`crates/iney-platform`](crates/iney-platform) | Native Wayland (wire protocol, xkbcommon, IME, non-blocking clipboard, DnD, touch), Win32 raw FFI backend, OS integration (`tray`, `hotkeys`, `menu`, `associations`), plus macOS & Android foundations |
| [`crates/iney-runtime`](crates/iney-runtime) | `io_uring` / `epoll` reactor, `LocalExecutor`, timers, cancellation, external `Executor` adapter |
| [`crates/iney-math`](crates/iney-math) | `Point`, `Size`, `Rect`, `Edges`, `Corners`, `Transform2D`, linear sRGB / OKLCH `Color` |
| [`crates/iney-router`](crates/iney-router) | `:id`/`*` route patterns, `Router` & `TypedRouter`, sync/async guards, `DeepLinkPolicy`, `router_outlet` |
| [`crates/iney-i18n`](crates/iney-i18n) | BCP 47 locales, Unicode CLDR plurals, ICU/Fluent templates, localized formatters, RTL, translation audit |
| [`crates/iney-storage`](crates/iney-storage) | XDG `AppDirs`, atomic `KvStore` (JSON / binary `INYS`), schema migrations, LRU `DiskCache`, `persisted_signal` |
| [`crates/iney-db`](crates/iney-db) | Bundled SQLite with WAL reader/writer pooling, migrations, query builder, FTS5, async execution, reactive live queries |
| [`crates/iney-plugins`](crates/iney-plugins) | Sandboxed Rhai scripting, `UiSkin` themes, SVG `IconRegistry` packs, dynamic locale packs, runtime `.iney` templates/overrides, native stdio LSP client, `PluginManager` |
| [`crates/iney-net`](crates/iney-net) | HTTP/1.1 streaming, TLS 1.3 (`rustls`), RFC 6455 WebSocket, bounded header/frame guards |
| [`crates/iney-audio`](crates/iney-audio) | `PipeWire` via `dlopen`, wait-free SPSC ringbuffer, DSP/resampler, `symphonia` streaming decode |
| [`crates/iney-video`](crates/iney-video) | BT.709 NV12 -> RGBA8, `AvSyncClock`, hardware decoder capability probes |
| [`crates/iney-lsp`](crates/iney-lsp) | Standalone zero-dependency Language Server Protocol (LSP) server for `.iney` files |
| [`crates/iney-cli`](crates/iney-cli) | Developer CLI (`new`, `i18n-audit`, `dist`, `lsp`) |

---

## Examples & Development Commands

Requirements: Rust `1.96+` (Edition 2024).

### Running Examples

```bash
# Flagship IDE showcase: multi-tab code editor, modal Vim editing, native stdio LSP bridge
# (diagnostics, completion, hover, go-to-definition, code actions, rename, formatting),
# integrated PTY terminal, Liquid Glass & Rhai Extensions Manager, and SQLite/KvStore state
cargo run --release -p iney-code-editor

# Layer 1-2: multi-screen app (.iney + include_locales! + router + storage + file_dialog)
cargo run --release -p iney-dsl-demo

# Layer 3: fully custom design system without iney-ui (3.4 MB dist binary)
cargo run --release -p iney-custom-ui

# Layer 4: virtualized 100,000-message chat + live RAM/FPS telemetry HUD
cargo run --release -p iney-showcase

# Component gallery: iney-ui widgets, OKLCH themes, tables, trees, animations, and i18n
cargo run --release -p iney-ui-gallery

# Media & networking: NV12 video, PipeWire audio, TLS 1.3 + HTTP streaming
cargo run --release -p iney-media-demo
```

Useful runtime environment variables:

- `INEY_BACKEND=cpu` — force `CpuRenderer` (`wl_shm`) instead of Vulkan;
- `INEY_MAX_FPS=60` — cap frame rate on top of vsync;
- `INEY_MAX_FRAMES=15` — render exactly `N` frames and exit with a telemetry summary.

### Verification & CI Gate

```bash
# Formatting + clippy::pedantic -D warnings + workspace tests + partial-feature matrix
./scripts/ci-check.sh

# Same gate + mandatory live Vulkan GPU test suite (INEY_REQUIRE_VULKAN=1)
./scripts/ci-check.sh --gpu
```

---

## Platform Status

- **Linux (Wayland + Vulkan 1.3+ DMA-BUF / CPU `wl_shm` + `io_uring` + `PipeWire`)**: Primary end-to-end desktop path, fully implemented and covered by headless and live Vulkan test suites.
- **Windows (Win32)**: Raw FFI `Win32Platform`, unified desktop runner, `VK_KHR_win32_surface`, GDI fallback, IMM32 IME, DWM chrome, and WASAPI audio are implemented, with `x86_64-pc-windows-gnu` cross-compilation support.
- **macOS / Android**: Platform backend state machines and contracts (`AppKit`/`Metal` and `NativeActivity`/`ANativeWindow` + safe-area insets + IME) are integrated into the workspace with `aarch64-linux-android` cross-build support; native Objective-C / NDK surface bridges are in active development.

## License

Licensed under the [MIT License](LICENSE).
