# Iney — Project Philosophy

Iney is an independent, native-first GUI framework in Rust built to create **fast, lightweight, cross-platform native applications of any scale** — from tiny system utilities to demanding, AAA-caliber desktop software.

Developers should never be forced to choose between native performance, visual craft, rich functionality, and ergonomics. Iney is designed to scale cleanly from a single-screen utility to an IDE, graphics tool, messenger, or multimedia studio without imposing architectural ceilings.

## Core Principles

- **Native First** — talk directly to native OS APIs and render with a dedicated GPU/CPU engine, with no WebView or browser runtime.
- **Zero Work When Idle** — when nothing changes, the engine executes zero work and performs zero redraws.
- **Pay Only for What You Use** — unused subsystems must never add compile-time bloat, binary size, or runtime overhead.
- **Fine-Grained Reactivity** — update only the concrete properties that changed without rebuilding or diffing the entire UI tree.
- **Compile-Time First** — move parsing, validation, and static wiring into compile time wherever possible.
- **Minimal Dependencies** — keep core primitives self-contained and dependency-light, pulling in mature external crates only where they deliver clear reliability and standards compliance.
- **Cross-Platform First** — expose a unified application API layered cleanly over native platform implementations.

## Architecture Overview

| Subsystem | Capabilities |
| --- | --- |
| `iney-core` | Flat arena scene graph, Flex/Grid/Stack/ContainerQuery layout, events, focus, TopLayer/Anchor, virtualization, spring animations |
| `iney-reactive` | Signals, effects, memos, scopes, Scoped Context DI, async resources and actions |
| `iney-render` | Vulkan 1.3+, CPU fallback, SDF primitives, gradients, shadows, Dual-Kawase blur, batched atlas, DMA-BUF |
| `iney-text` | Text shaping (Parley + Swash), BiDi, emoji, rich text, bounded Markdown, `CodeDocument` editing |
| `iney-ui` | Components, WCAG AA OKLCH themes, `UiSkin`, dialogs, data tables, trees, file picker, command palette, `code_editor` (Vim, snippets, LSP popups) |
| `iney-dsl` | Zero-dependency compiled `.iney` UI DSL, `#[component]`, compile-time `include_locales!` |
| `iney-platform` | Pure-Rust Wayland wire protocol, raw Win32 FFI backend, OS integration, plus macOS and Android backend foundations |
| `iney-runtime` | `io_uring` / `epoll` reactor, async `LocalExecutor`, timers, task cancellation |
| `iney-math` | 2D geometry, transforms, and linear sRGB / OKLCH color spaces |
| `iney-router` | Reactive navigation, typed routes, guards, deep links, animated transitions |
| `iney-storage` | Atomic KV store, schema migrations, LRU disk cache, persisted signals |
| `iney-db` | Bundled SQLite with WAL reader/writer pooling, migrations, query builder, FTS5, reactive live queries |
| `iney-plugins` | Sandboxed Rhai scripting, `UiSkin` themes, SVG icon packs, dynamic locales, runtime `.iney` overrides, stdio LSP client |
| `iney-i18n` | Reactive localization, Unicode CLDR plurals, formatters, RTL, translation audit |
| `iney-net` | HTTP/1.1 streaming, TLS 1.3 (`rustls`), RFC 6455 WebSocket |
| `iney-audio` | `PipeWire` via `dlopen`, lock-free SPSC ringbuffer, DSP, `symphonia` decoding |
| `iney-video` | Frame presentation, BT.709 NV12 -> RGBA8, A/V sync, hardware decode probes |
| `iney-lsp` / `iney-cli` | Standalone zero-dependency `.iney` Language Server and developer CLI |

Linux (Wayland + Vulkan 1.3+ / `wl_shm`) is the primary end-to-end desktop path. The Windows Win32 backend, desktop runner, `VK_KHR_win32_surface`, GDI fallback, and WASAPI audio are implemented and cross-checked. macOS (`AppKit`/`Metal`) and Android (`NativeActivity`/`ANativeWindow`) backend contracts are integrated into the workspace, with native surface bridges in active development.

## Engineering Standards

### Performance & Efficiency

- Minimal CPU, RAM, and VRAM footprint, instant startup, and steady responsiveness under load.
- Event-driven main loop with zero background polling or idle redraws.
- Lazy allocation, buffer reuse, and bounded caches throughout.
- Minimal allocations, copies, and synchronization on hot paths.
- Compact data structures (`SceneNode` = 192 B), generational arenas, dirty flags, and `O(visible)` virtualization.
- GPU batching, instancing, and zero-copy paths where supported.
- No blocking I/O or heavy computation on the UI thread.
- Structured async execution with cancellation, backpressure, and explicit lifetimes.
- Strictly opt-in heavy subsystems so small apps never pay the cost of large ones.
- Performance claims backed by measurements: frame time, input latency, startup time, idle CPU, RAM, VRAM, and binary size.

### Architecture & Code Quality

- Modular crates with clear boundaries and minimal cross-coupling.
- Ergonomic, strongly typed, composable Rust APIs without unnecessary abstraction layers.
- Safe Rust by default; `unsafe` only where justified and documented with explicit safety invariants (`unsafe_op_in_unsafe_fn = "deny"`).
- RAII resource ownership and bounded memory growth.
- Predictable error handling and graceful fallback paths.
- Strict `rustfmt` and `clippy::pedantic` hygiene (`-D warnings`) paired with deterministic headless and GPU tests.
- Native-grade input, text shaping, HiDPI scaling, accessibility, and OS integration.
- Never trade correctness, memory safety, or maintainability for brittle micro-optimizations.

## Direction

Full native parity across Linux, Windows, macOS, and Android; multi-window workspaces; GPU canvas and vector tooling; deep IDE-grade text and language support; system accessibility; and frictionless developer tooling.

Every new capability should expand what developers can build without increasing the baseline cost of existing applications.

**Iney aims to stay effortless for small apps, uncompromisingly fast for complex ones, and versatile enough to power any native software.**
