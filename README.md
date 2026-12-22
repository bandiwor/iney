# Iney

**Iney** — самостоятельный native-first GUI-фреймворк на Rust для создания быстрых, легковесных и кроссплатформенных нативных приложений: от небольших утилит до сложных продуктов уровня IDE, мессенджеров и мультимедийных студий.

Без WebView, без JavaScript-рантайма, без Virtual DOM и без налога за неиспользуемые подсистемы.

- **Native First** — нативные API ОС, собственный GPU-рендеринг на Vulkan 1.3+ (DMA-BUF) с автоматическим CPU-fallback (`wl_shm`), нативный текст (Parley + Swash, BiDi, emoji, IME).
- **Zero Work When Idle** — событийный цикл (`io_uring` / `epoll`) без polling и лишних перерисовок; **0.0% CPU в простое**, анимации автоматически засыпают после затухания пружин.
- **Pay Only for What You Use** — гранулярные Cargo-фичи: стандартные приложения не компилируют `rustls` и `symphonia`, а кастомный UI без `iney-ui` не тянет ни байта встроенной библиотеки виджетов.
- **Fine-Grained Reactivity** — сигналы, мемо, эффекты, асинхронные ресурсы/экшены и Scoped Context DI обновляют только затронутые свойства конкретных узлов (`NodePatch`) без перестроения дерева.
- **Compile-Time First** — Sass-подобный DSL (`.iney` и инлайн `ui!`), статический `#[component]` и `include_locales!` (валидация JSON/KV, ICU-шаблонов, плейсхолдеров и полноты переводов на этапе `cargo check`) имеют **0 внешних зависимостей** и компилируются напрямую в статический Rust-код.

Подробнее о принципах — в [PHILOSOPHY.md](PHILOSOPHY.md).

---

## Четыре уровня абстракции — один движок

Все уровни компилируются в один и тот же плоский граф сцены (`Scene` + `NodePatch` + `DisplayList`). Переход между уровнями выполняется локально — для одного виджета, экрана или подсистемы — без переписывания приложения.

### Уровень 1 · Быстрый старт (`.iney` + JSON i18n + роутер + `Shell::desktop()`)

Подключите `iney` с фичами по умолчанию, опишите экраны в `.iney`, а переводы — в обычных JSON-файлах:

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
        .theme(ThemeMode::System) // авто-синхронизация Dark/Light, HighContrast, ReducedMotion ОС
        .catalog(include_locales!("locales/", default = "en-US")) // валидация JSON/ICU на cargo check
        .storage_auto() // XDG AppDirs + атомарный JSON KvStore + авто-flush на выходе
        .routes(|r| {
            r.transition(TransitionKind::SlideFade)
                .persist_history("nav.history")
                .screen("home", "/", || include_ui!("ui/home.iney"))
                .screen("settings", "/settings", || include_ui!("ui/settings.iney"))
                .fallback("home")
        })
        .shell(Shell::desktop()) // адаптивный CSD/SSD titlebar + фон темы + слой тостов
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

### Уровень 2 · Гибкая прикладная архитектура

Когда нужен собственный корневой layout, DI-сервисы, типизированные маршруты или свой async-executor (например, Tokio/Smol):

- `.provide(MyService::new())` / `.provide_with(|ctx| ...)` -> `use_context::<MyService>()` из любого экрана;
- `.run_view(|ctx: &AppContext| ...)` + `ctx.take_outlet()` для встраивания анимированного роутера в кастомную раскладку;
- `TypedRouter<AppRoute>`, синхронные и асинхронные route guards, `DeepLinkPolicy` allowlist;
- `persisted_signal(&store, "key", default)`, миграции схемы `KvStore` (JSON или бинарный `INYS`), ограниченный LRU `DiskCache`;
- `create_resource`, `create_async_action`, `.executor(...)`, хуки `.on_start(...)` и `.on_shutdown(...)`.

### Уровень 3 · Собственный UI и дизайн-система (без `iney-ui`)

Отключите фичи по умолчанию и оставьте только ядро (и при желании `dsl`):

```toml
[dependencies]
iney = { version = "0.1", default-features = false, features = ["dsl"] }
```

Опишите собственные токены дизайна через `provide_context`, собирайте статические компоненты через `#[component]` (с именованными пропсами, `#[prop(default)]`, именованными `slot <name>` и `children: Vec<View>`) поверх базовых примитивов `iney::core` и стиль-независимых headless-контроллеров (`FieldValidation` `:user-invalid`, `RovingNav`, `Disclosure`, `SelectionState`):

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

Полный рабочий пример — в [`examples/custom-ui`](examples/custom-ui).

### Уровень 4 · Engine / Pro / AAA

Прямой доступ без обёрток ко всем слоям движка — и их можно свободно комбинировать на одном экране с `.iney`-интерфейсом:

- `iney::core` (`Scene`, `NodePatch`, `PatchQueue`, `virtual_list` на 100 000+ элементов с O(visible) памятью, top-layer `modal_dialog` и anchor-positioned `popover`);
- `iney::render` (`VulkanRenderer`, `CpuRenderer`, `DisplayList`, SDF-примитивы, blur, аппаратные timestamp-замеры GPU);
- `iney::text` (`TextEngine`, `ShapedText`, `RichText`, Markdown с защитными лимитами);
- `iney::runtime` (`Reactor` на `io_uring`/`epoll`, `LocalExecutor`, `CancelHandle`);
- `iney::net` (HTTP/1.1 streaming, TLS 1.3 `rustls`, RFC 6455 WebSocket), `iney::audio` (`PipeWire`, DSP, `symphonia`), `iney::video` (BT.709 NV12 -> RGBA8, `AvSyncClock`).

---

## Cargo-фичи и размеры бинарников (*Pay Only for What You Use*)

| Фича | По умолчанию | Что подключает |
|---|:---:|---|
| *(ядро)* | всегда | `iney-core`, `iney-reactive`, `iney-runtime`, `iney-platform`, `iney-render`, `iney-text`, `iney-math` |
| `ui` | да | `iney-ui` (OKLCH-темы WCAG AA, виджеты, titlebar, диалоги, `data_table`, `tree_view`, `file_dialog`) |
| `dsl` | да | `iney-dsl` (`ui!`, `include_ui!`, `#[component]`, `include_locales!`) — 0 внешних зависимостей |
| `router` | да | `iney-router` (маршруты `:id`/`*`, deep-link policy, sync/async guards, пружинные переходы) |
| `i18n` | да | `iney-i18n` (JSON/KV каталоги, Unicode CLDR plurals, форматирование, RTL, аудит) |
| `storage` | да | `iney-storage` (`AppDirs`, атомарный `KvStore`, LRU `DiskCache`, `persisted_signal`) |
| `net` | нет | `iney-net` (HTTP streaming, TLS 1.3 `rustls`, WebSocket) |
| `audio` | нет | `iney-audio` (`PipeWire`, wait-free SPSC ringbuffer, DSP, `symphonia`) |
| `video` | нет | `iney-video` (NV12 -> RGBA8, `AvSyncClock`, аппаратные пробы VA-API/`dav1d`) |
| `media` | нет | `["audio", "video"]` |
| `full` | нет | Все подсистемы |

**Измеренные размеры stripped-бинарников (`cargo build --profile dist`, LTO fat, single CGU, Linux x86\_64):**

| Пример / профиль | Фичи `iney` | Размер бинарника |
|---|---|---:|
| [`iney-custom-ui`](examples/custom-ui) | `default-features = false, features = ["dsl"]` | **3.4 MB** |
| [`iney-dsl-demo`](examples/dsl-demo) | `default` (`ui`, `dsl`, `router`, `i18n`, `storage`) | **4.4 MB** |
| [`iney-media-demo`](examples/media-demo) | `ui`, `net` (`rustls`), `media` (`symphonia`, `PipeWire`, video) | **6.7 MB** |

---

## Синтаксис `.iney` и `ui!`

| Конструкция | Пример | Во что компилируется |
|---|---|---|
| Иерархия отступами | `col` -> `row` -> `text(...)` | Прямые вызовы `View::child(...)` |
| Размеры, цвета и флаги | `padding = (8px, 16px)`, `w = 100%`, `bg = #2563eb`, `center`, `mono`, `trim`, `muted` | Константные `f32`, `Length`, линейный `Color` на этапе компиляции |
| Sass-токены темы | `bg = $surface`, `color = $text_muted`, `border = (1px, $border_subtle)`, `$is_dark` | Единый hoisted `use_context::<Theme>()` на файл/компонент (0 ссылок на `iney-ui`, если не используются) |
| Состояние и вычисления | `state hovered = false`, `signal tab = ws.tab`, `computed active = open && mode == target`, `memo x = ...` | Zero-cost `Signal` / `Clone`-замыкание / `Memo`; прямое чтение и запись (`open = false`, `n += 1`) без `.get()` / `.get_untracked()` |
| Двусторонний биндинг и события | `bind = ws.find_query`, `pressable(..., @click = open = false)`, `@hover(h) = hovered = h`, `@click_async = ...` | `.bind_text(...)` + `.on_text_change(...)`, `toggle()`, `.on_click(...)`, `.on_hover(...)` |
| Локализация и роутинг | `@t("hero.title")`, `@t("tasks", n = count)`, `@nav = "/settings"`, `@nav = back` | Захват `I18n`/`Router` из контекста **один раз** вне замыканий |
| Управление потоком | `when cond`, `@for x in iter when guard` + `empty`, `@if` / `@match`, `if` / `for`, `@view expr` | `.visible_when(...)`, `.bind_children_when(...)`, `dynamic_view_eq(...)`, нативные `if`/`for` |
| Кастомные компоненты | `include_component!`, `SurfacePanel(title = "Hi")` + `slot header` + дети | `Component::render(...)` с авто-захватом клонов и авто-`Rc` для общих `impl Fn` пропов |

---

## Детерминированное тестирование (`iney::testing`)

Любую конфигурацию `App` можно запустить без дисплея и GPU через `App::into_headless(w, h)` или `App::into_headless_view(w, h, ...)`:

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

## Структура воркспейса

| Крейт | Назначение |
|---|---|
| [`crates/iney`](crates/iney) | Главный многоуровневый фасад: `App`, `AppContext`, `Shell`, `prelude`, `testing`, гигиеничные макросы |
| [`crates/iney-core`](crates/iney-core) | Плоская arena-сцена (`SceneNode` = 192 B), layout (Flex/Grid/Stack/ContainerQuery), TopLayer/Anchor, `VirtualList`, headless-примитивы, `Component`, пружинные анимации |
| [`crates/iney-reactive`](crates/iney-reactive) | `Signal`, `Memo`, `Effect`, `Scope`, `Resource`, `AsyncAction`, Scoped Context DI |
| [`crates/iney-render`](crates/iney-render) | Vulkan 1.3+ (SDF, градиенты, тени, blur, GPU timestamps, batched atlas upload, DMA-BUF) + `CpuRenderer` |
| [`crates/iney-text`](crates/iney-text) | Parley + Swash shaping, `O(log L)` BiDi hit-testing, emoji, `RichText`, Markdown с лимитами, редактирование |
| [`crates/iney-ui`](crates/iney-ui) | OKLCH-темы с WCAG AA, CSD/SSD titlebar, формы, диалоги, `data_table`, `tree_view`, `resizable_split`, `file_dialog` |
| [`crates/iney-dsl`](crates/iney-dsl) | Zero-dep proc-macro компилятор `.iney` / `ui!`, `#[component]` и compile-time `include_locales!` |
| [`crates/iney-platform`](crates/iney-platform) | Нативный Wayland (wire protocol, IME, non-blocking clipboard, DnD, touch) и Win32-бэкенд |
| [`crates/iney-runtime`](crates/iney-runtime) | `io_uring` / `epoll` реактор, `LocalExecutor`, таймеры, отмена задач, адаптер внешних `Executor` |
| [`crates/iney-math`](crates/iney-math) | `Point`, `Size`, `Rect`, `Edges`, `Corners`, `Transform2D`, линейный sRGB / OKLCH `Color` |
| [`crates/iney-router`](crates/iney-router) | Паттерны `:id`/`*`, `Router` и `TypedRouter`, sync/async guards, `DeepLinkPolicy`, `router_outlet` |
| [`crates/iney-i18n`](crates/iney-i18n) | BCP 47, CLDR plurals, ICU/Fluent-шаблоны, локализованные форматтеры, RTL, аудит |
| [`crates/iney-storage`](crates/iney-storage) | XDG `AppDirs`, атомарный `KvStore` (JSON / `INYS`), миграции, LRU `DiskCache`, `persisted_signal` |
| [`crates/iney-net`](crates/iney-net) | HTTP/1.1 streaming, TLS 1.3 (`rustls`), RFC 6455 WebSocket, защитные лимиты заголовков и кадров |
| [`crates/iney-audio`](crates/iney-audio) | `PipeWire` через `dlopen`, SPSC ringbuffer, DSP/resampler, потоковое декодирование `symphonia` |
| [`crates/iney-video`](crates/iney-video) | BT.709 NV12 -> RGBA8, `AvSyncClock`, пробы аппаратного декодирования |

---

## Примеры и команды разработки

Требования: Rust `1.96+` (Edition 2024).

### Запуск живых примеров

```bash
# Уровень 1–2: многоэкранное приложение (.iney + include_locales! + router + storage + file_dialog)
cargo run --release -p iney-dsl-demo

# Уровень 3: полностью кастомная дизайн-система без iney-ui (3.4 MB dist)
cargo run --release -p iney-custom-ui

# Уровень 4: виртуализированный чат на 100 000 сообщений + живой RAM/FPS HUD
cargo run --release -p iney-showcase

# Галерея всех компонентов iney-ui, тем OKLCH, таблиц, деревьев, анимаций и i18n
cargo run --release -p iney-ui-gallery

# Мультимедиа и сеть: NV12 видео, PipeWire аудио, TLS 1.3 + HTTP streaming
cargo run --release -p iney-media-demo
```

Полезные переменные окружения при запуске:

- `INEY_BACKEND=cpu` — принудительный запуск через `CpuRenderer` (`wl_shm`) вместо Vulkan;
- `INEY_MAX_FPS=60` — ограничение FPS поверх vsync;
- `INEY_MAX_FRAMES=15` — отрендерить ровно N кадров и выйти со сводкой телеметрии.

### Проверка качества и CI

```bash
# Форматирование + clippy::pedantic -D warnings + все тесты + feature-матрица
./scripts/ci-check.sh

# То же самое + обязательный прогон живых Vulkan GPU-тестов (INEY_REQUIRE_VULKAN=1)
./scripts/ci-check.sh --gpu
```

---

## Статус платформ

- **Linux (Wayland + Vulkan 1.3+ DMA-BUF / CPU `wl_shm` + `io_uring` + `PipeWire`):** основной сквозной путь, работает полностью и покрыт тестами (включая живые Vulkan-тесты).
- **Windows (Win32):** платформенный бэкенд, единый desktop-runner, `VK_KHR_win32_surface` и WASAPI реализованы; кросс-сборка `x86_64-pc-windows-gnu` проверяется на CI.
- **macOS / Android:** платформенные бэкенды (`AppKit` / `Android` lifecycle + `SurfaceView`) и кросс-сборка `aarch64-linux-android` интегрированы в воркспейс.

## Лицензия

Двойная лицензия: `MIT OR Apache-2.0`.
