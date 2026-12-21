//! Multi-buffer IDE workspace controller backed by `DockTree`, `TreeViewState`, and per-buffer
//! `CodeEditorState` instances (shared live across detached OS windows!).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use iney::prelude::*;

use crate::analyzer::{OutlineSymbol, analyze_buffer, extract_symbols};

/// One open or discoverable document buffer inside the workspace.
#[derive(Clone)]
pub struct BufferEntry {
    pub id: String,
    pub title: String,
    pub path: Option<PathBuf>,
    pub language: SyntaxLanguage,
    pub editor: CodeEditorState,
    pub symbols: Signal<Vec<OutlineSymbol>>,
}

impl std::fmt::Debug for BufferEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BufferEntry")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("language", &self.language)
            .finish_non_exhaustive()
    }
}

/// One cross-buffer workspace search match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub buffer_id: String,
    pub buffer_title: String,
    pub line: usize,
    pub col: usize,
    pub byte_offset: usize,
    pub preview: String,
}

/// Active sidebar tool tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarMode {
    Explorer,
    Search,
    Outline,
}

/// Active bottom panel tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BottomTab {
    Problems,
    Output,
    Metrics,
}

/// Central reactive IDE workspace state shared across primary and detached windows.
#[derive(Clone)]
pub struct Workspace {
    pub buffers: Rc<RefCell<HashMap<String, BufferEntry>>>,
    pub dock: Rc<RefCell<DockTree>>,
    pub tabs: Signal<Vec<TabItem>>,
    pub active_id: Signal<Option<String>>,
    pub tree_roots: Signal<Vec<TreeNode>>,
    pub tree_state: TreeViewState,
    pub sidebar_mode: Signal<SidebarMode>,
    pub sidebar_open: Signal<bool>,
    pub sidebar_width: Signal<f32>,
    pub bottom_open: Signal<bool>,
    pub bottom_tab: Signal<BottomTab>,
    pub bottom_height: Signal<f32>,
    pub show_minimap: Signal<bool>,
    pub find_open: Signal<bool>,
    pub replace_open: Signal<bool>,
    pub find_query: Signal<String>,
    pub replace_query: Signal<String>,
    pub find_case_sensitive: Signal<bool>,
    pub find_focus: FocusHandle,
    pub global_search_query: Signal<String>,
    pub palette_open: Signal<bool>,
    pub output_log: Signal<Vec<String>>,
    pub next_scratch_num: Signal<usize>,
    pub detached_count: Signal<usize>,
    /// Bumps whenever any buffer's dirty/diagnostic/open state changes so tab badges refresh cleanly.
    pub tabs_revision: Signal<u64>,
}

impl std::fmt::Debug for Workspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Workspace")
            .field("buffers", &self.buffers.borrow().len())
            .field("active_id", &self.active_id.get_untracked())
            .finish_non_exhaustive()
    }
}

impl Workspace {
    /// Initializes a workspace with rich starter buffers plus optional real disk files discovered
    /// in the current repository directory.
    pub fn new(include_disk_files: bool) -> Self {
        let mut dock = DockTree::new();
        let ws = Self {
            buffers: Rc::new(RefCell::new(HashMap::new())),
            dock: Rc::new(RefCell::new(dock.clone())),
            tabs: create_signal(Vec::new()),
            active_id: create_signal(None),
            tree_roots: create_signal(Vec::new()),
            tree_state: TreeViewState::new(),
            sidebar_mode: create_signal(SidebarMode::Explorer),
            sidebar_open: create_signal(true),
            sidebar_width: create_signal(248.0),
            bottom_open: create_signal(true),
            bottom_tab: create_signal(BottomTab::Problems),
            bottom_height: create_signal(175.0),
            show_minimap: create_signal(true),
            find_open: create_signal(false),
            replace_open: create_signal(false),
            find_query: create_signal(String::new()),
            replace_query: create_signal(String::new()),
            find_case_sensitive: create_signal(false),
            find_focus: FocusHandle::new(),
            global_search_query: create_signal(String::new()),
            palette_open: create_signal(false),
            output_log: create_signal(vec![String::from(
                "[ready] Iney Studio initialized — 0.0% idle CPU native Vulkan/SDF renderer",
            )]),
            next_scratch_num: create_signal(1),
            detached_count: create_signal(0),
            tabs_revision: create_signal(1),
        };

        // Seed rich built-in project files covering Rust, `.iney` DSL, JSON, and TOML.
        ws.register_buffer("src/main.rs", "main.rs", None, STARTER_RUST);
        ws.register_buffer("ui/studio.iney", "studio.iney", None, STARTER_INEY);
        ws.register_buffer("config/theme.json", "theme.json", None, STARTER_JSON);
        ws.register_buffer("Cargo.toml", "Cargo.toml", None, STARTER_TOML);

        let mut disk_nodes = Vec::new();
        if include_disk_files {
            for rel in [
                "Cargo.toml",
                "README.md",
                "crates/iney/src/lib.rs",
                "crates/iney/src/prelude.rs",
                "examples/dsl-demo/src/main.rs",
                "examples/dsl-demo/ui/home.iney",
            ] {
                let path = PathBuf::from(rel);
                if path.is_file()
                    && let Ok(contents) = std::fs::read_to_string(&path)
                {
                    let id = format!("disk:{rel}");
                    let title = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(rel)
                        .to_owned();
                    let lang = SyntaxLanguage::from_path(&title);
                    ws.register_buffer(&id, &title, Some(path), &contents);
                    disk_nodes.push(
                        TreeNode::leaf(id, rel)
                            .vector_icon(vector_icon_for_lang(lang))
                            .badge(lang.label()),
                    );
                }
            }
        }

        // Open the first three starter tabs inside the primary DockTree pane.
        let root_pane = dock.all_pane_ids()[0];
        for id in ["src/main.rs", "ui/studio.iney", "config/theme.json"] {
            if let Some(entry) = ws.buffers.borrow().get(id) {
                dock.add_tab(
                    root_pane,
                    DockTab::new(entry.id.clone(), entry.title.clone()),
                );
            }
        }
        let _ = dock.set_active_tab(root_pane, "src/main.rs");
        *ws.dock.borrow_mut() = dock;

        // Build hierarchical Explorer tree with unified pure-vector icons.
        let mut roots = vec![
            TreeNode::branch(
                "folder:project",
                "iney-studio",
                vec![
                    TreeNode::branch(
                        "folder:src",
                        "src",
                        vec![
                            TreeNode::leaf("src/main.rs", "main.rs")
                                .vector_icon(vector_icon_for_lang(SyntaxLanguage::Rust))
                                .badge("rs"),
                        ],
                    )
                    .vector_icon(Icon::Folder),
                    TreeNode::branch(
                        "folder:ui",
                        "ui",
                        vec![
                            TreeNode::leaf("ui/studio.iney", "studio.iney")
                                .vector_icon(vector_icon_for_lang(SyntaxLanguage::Iney))
                                .badge("iney"),
                        ],
                    )
                    .vector_icon(Icon::Folder),
                    TreeNode::branch(
                        "folder:config",
                        "config",
                        vec![
                            TreeNode::leaf("config/theme.json", "theme.json")
                                .vector_icon(vector_icon_for_lang(SyntaxLanguage::Json))
                                .badge("json"),
                        ],
                    )
                    .vector_icon(Icon::Folder),
                    TreeNode::leaf("Cargo.toml", "Cargo.toml")
                        .vector_icon(vector_icon_for_lang(SyntaxLanguage::Toml))
                        .badge("toml"),
                ],
            )
            .vector_icon(Icon::Files)
            .badge("4"),
        ];
        if !disk_nodes.is_empty() {
            roots.push(
                TreeNode::branch("folder:disk", "workspace (disk)", disk_nodes)
                    .vector_icon(Icon::HardDrive)
                    .badge("disk"),
            );
        }

        ws.tree_roots.set(roots);
        ws.tree_state.set_expanded("folder:project", true);
        ws.tree_state.set_expanded("folder:src", true);
        ws.tree_state.set_expanded("folder:ui", true);
        ws.tree_state.set_expanded("folder:config", true);
        ws.tree_state
            .selected
            .set(Some(String::from("src/main.rs")));

        ws.active_id.set(Some(String::from("src/main.rs")));
        ws.sync_tabs();
        ws
    }

    /// Registers a buffer and wires a fine-grained reactive effect for live diagnostics & outline.
    pub fn register_buffer(
        &self,
        id: &str,
        title: &str,
        path: Option<PathBuf>,
        content: &str,
    ) -> BufferEntry {
        let lang = SyntaxLanguage::from_path(title);
        let editor = CodeEditorState::new(content, lang);
        let symbols = create_signal(extract_symbols(content, lang));
        let initial_diags = analyze_buffer(content, lang);
        editor.set_diagnostics(initial_diags);

        let entry = BufferEntry {
            id: id.to_owned(),
            title: title.to_owned(),
            path,
            language: lang,
            editor: editor.clone(),
            symbols,
        };
        self.buffers
            .borrow_mut()
            .insert(id.to_owned(), entry.clone());

        // Live reactive diagnostics + symbol outline on every content edit!
        let ws_rev = self.clone();
        let ed_watch = editor.clone();
        let syms_watch = symbols;
        let first_run = std::cell::Cell::new(true);
        create_effect(move || {
            let _ = ed_watch.content_version.get();
            if first_run.replace(false) {
                return;
            }
            let snapshot = ed_watch.text();
            let cur_lang = ed_watch.language.get_untracked();
            ed_watch.set_diagnostics(analyze_buffer(&snapshot, cur_lang));
            syms_watch.set(extract_symbols(&snapshot, cur_lang));
            ws_rev.sync_tabs();
        });

        let ws_dirty = self.clone();
        let dirty_first = std::cell::Cell::new(true);
        create_effect(move || {
            let _ = editor.dirty.get();
            if !dirty_first.replace(false) {
                ws_dirty.sync_tabs();
            }
        });

        entry
    }

    /// Returns the currently active [`BufferEntry`], if any.
    pub fn active_buffer(&self) -> Option<BufferEntry> {
        let id = self.active_id.get_untracked()?;
        self.buffers.borrow().get(&id).cloned()
    }

    /// Opens `id` in the tab bar (if it is a registered file buffer) and focuses it.
    pub fn open_buffer(&self, id: &str) -> bool {
        let Some(entry) = self.buffers.borrow().get(id).cloned() else {
            return false;
        };
        {
            let mut dock = self.dock.borrow_mut();
            let pane = dock.all_pane_ids().first().copied().unwrap_or(PaneId(1));
            dock.add_tab(pane, DockTab::new(entry.id.clone(), entry.title.clone()));
            let _ = dock.set_active_tab(pane, &entry.id);
        }
        self.active_id.set(Some(entry.id.clone()));
        self.tree_state.selected.set(Some(entry.id.clone()));
        self.sync_tabs();
        // Keep active Find query synchronized when switching tabs.
        let fq = self.find_query.get_untracked();
        if self.find_open.get_untracked() && !fq.is_empty() {
            entry
                .editor
                .update_search(fq, self.find_case_sensitive.get_untracked());
        }
        entry.editor.focus.focus();
        self.log(format!("Opened {}", entry.id));
        true
    }

    /// Creates a new untitled Rust scratch buffer, adds it to Explorer & Tab Bar, and focuses it.
    pub fn create_new_file(&self) -> String {
        let num = self.next_scratch_num.get_untracked();
        self.next_scratch_num.set(num + 1);
        let id = format!("scratch/untitled_{num}.rs");
        let title = format!("untitled_{num}.rs");
        let template = format!(
            "// Untitled buffer #{num}\npub fn run_{num}() -> &'static str {{\n    \"Hello from Iney Studio!\"\n}}\n"
        );
        self.register_buffer(&id, &title, None, &template);
        self.tree_roots.update(|roots| {
            if let Some(proj) = roots.first_mut() {
                proj.children.push(
                    TreeNode::leaf(id.clone(), title.clone())
                        .vector_icon(vector_icon_for_lang(SyntaxLanguage::Rust))
                        .badge("rs"),
                );
            }
        });
        let _ = self.open_buffer(&id);
        self.log(format!("Created {id}"));
        id
    }

    /// Closes tab `id` from `DockTree` and switches cleanly to a neighbor tab (or empty state).
    pub fn close_tab(&self, id: &str) {
        let next_active = {
            let mut dock = self.dock.borrow_mut();
            let _ = dock.close_tab(id);
            dock.all_pane_ids()
                .first()
                .and_then(|&pane| dock.active_tab_in(pane))
                .map(|t| t.id.clone())
        };
        self.active_id.set(next_active.clone());
        if let Some(nid) = next_active {
            self.tree_state.selected.set(Some(nid));
        }
        self.sync_tabs();
        self.log(format!("Closed tab {id}"));
    }

    /// Saves the active buffer (writes to disk if backed by a file path; marks scratch clean).
    pub fn save_active(&self) -> Option<(String, bool)> {
        let buf = self.active_buffer()?;
        let saved_to_disk = if let Some(path) = &buf.path {
            if std::fs::write(path, buf.editor.text()).is_ok() {
                buf.editor.mark_saved();
                true
            } else {
                false
            }
        } else {
            buf.editor.mark_saved();
            false
        };
        self.sync_tabs();
        self.log(format!(
            "Saved {} ({})",
            buf.title,
            if saved_to_disk { "disk" } else { "memory" }
        ));
        Some((buf.title, saved_to_disk))
    }

    /// Detaches tab `id` into an independent floating OS utility window sharing live `CodeEditorState`!
    pub fn detach_tab_to_window(&self, id: &str, ctx: &AppContext) -> Option<WindowHandle> {
        let entry = self.buffers.borrow().get(id).cloned()?;
        let _detached = {
            let mut dock = self.dock.borrow_mut();
            dock.detach_tab(id)
        }?;
        let next_active = {
            let dock = self.dock.borrow();
            dock.all_pane_ids()
                .first()
                .and_then(|&pane| dock.active_tab_in(pane))
                .map(|t| t.id.clone())
        };
        self.active_id.set(next_active);
        self.sync_tabs();
        self.detached_count.update(|c| *c += 1);
        self.log(format!(
            "Detached `{}` into floating OS window",
            entry.title
        ));

        let title = format!("{} — Iney Studio (Detached)", entry.title);
        let ed = entry.editor.clone();
        let minimap_sig = self.show_minimap;
        let lang_label = entry.language.label();
        let file_id = entry.id;
        let handle = ctx.open_utility_window(title, Size::new(760.0, 520.0), move |child_ctx| {
            let theme = child_ctx.theme();
            let cfg = CodeEditorConfig {
                minimap_visible: Some(minimap_sig),
                ..CodeEditorConfig::default()
            };
            Shell::desktop()
                .with_subtitle(format!("{file_id} · {lang_label}"))
                .with_footer(move |fctx| {
                    let t = fctx.theme();
                    let ed_st = ed.clone();
                    col()
                        .w_full()
                        .bind_bg(move || t.get().surface)
                        .child(row().w_full().h(1.0).bind_bg(move || t.get().border_subtle))
                        .child(
                            row()
                                .w_full()
                                .h(25.0)
                                .px(12.0)
                                .gap(14.0)
                                .align_center()
                                .justify_between()
                                .child(
                                    text_reactive(move || {
                                        let (ln, col) = ed_st.cursor_line_col.get();
                                        let curs = ed_st.cursor_count.get();
                                        if curs > 1 {
                                            format!("Ln {ln}, Col {col}  ({curs} cursors)")
                                        } else {
                                            format!("Ln {ln}, Col {col}")
                                        }
                                    })
                                    .font_size(11.5)
                                    .font_family("monospace")
                                    .trim_text_box()
                                    .bind_text_color(move || t.get().text_muted),
                                )
                                .child(
                                    text(format!("Live Sync · {lang_label} · UTF-8"))
                                        .font_size(11.5)
                                        .trim_text_box()
                                        .bind_text_color(move || t.get().accent),
                                ),
                        )
                })
                .wrap(child_ctx, code_editor(theme, &entry.editor, cfg))
        });
        Some(handle)
    }

    /// Searches across ALL registered buffers and returns matching lines for the Search sidebar.
    pub fn search_workspace(&self, query: &str) -> Vec<SearchHit> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits = Vec::new();
        let mut ids: Vec<String> = self.buffers.borrow().keys().cloned().collect();
        ids.sort();
        for id in ids {
            if let Some(entry) = self.buffers.borrow().get(&id) {
                entry.editor.with_doc(|doc| {
                    for m in doc.find_all(q, false).into_iter().take(25) {
                        let (line, col) = doc.byte_to_line_col(m.start);
                        let preview = doc.line_str(line).unwrap_or("").trim().to_owned();
                        hits.push(SearchHit {
                            buffer_id: entry.id.clone(),
                            buffer_title: entry.title.clone(),
                            line,
                            col,
                            byte_offset: m.start,
                            preview,
                        });
                    }
                });
            }
        }
        hits
    }

    /// Opens the inline Find bar (optionally with Replace row) and focuses its input immediately.
    pub fn open_find(&self, with_replace: bool) {
        self.find_open.set(true);
        self.replace_open.set(with_replace);
        self.find_focus.focus();
        let q = self.find_query.get_untracked();
        if !q.is_empty()
            && let Some(buf) = self.active_buffer()
        {
            buf.editor
                .update_search(q, self.find_case_sensitive.get_untracked());
        }
    }

    pub fn close_find(&self) {
        self.find_open.set(false);
        self.replace_open.set(false);
        if let Some(buf) = self.active_buffer() {
            buf.editor.update_search("", false);
            buf.editor.focus.focus();
        }
    }

    pub fn log(&self, msg: impl Into<String>) {
        let entry = msg.into();
        self.output_log.update(|logs| {
            logs.push(entry);
            if logs.len() > 120 {
                logs.remove(0);
            }
        });
    }

    /// Rebuilds the reactive `tabs` signal from `DockTree` + current dirty/error states.
    pub fn sync_tabs(&self) {
        let dock_tabs: Vec<DockTab> = {
            let dock = self.dock.borrow();
            dock.all_pane_ids()
                .first()
                .map(|&pane| dock.tabs_in(pane).to_vec())
                .unwrap_or_default()
        };
        let buffers = self.buffers.borrow();
        let items: Vec<TabItem> = dock_tabs
            .into_iter()
            .filter_map(|dt| {
                let buf = buffers.get(&dt.id)?;
                let errs = buf.editor.error_count.get_untracked();
                let badge = (errs > 0).then(|| format!("{errs}"));
                Some(
                    TabItem::new(buf.id.clone(), buf.title.clone())
                        .with_vector_icon(vector_icon_for_lang(buf.language))
                        .with_dirty(buf.editor.dirty.get_untracked())
                        .with_badge(badge),
                )
            })
            .collect();
        batch(|| {
            self.tabs.set(items);
            self.tabs_revision.update(|v| *v = v.wrapping_add(1));
        });
    }
}

pub const fn vector_icon_for_lang(lang: SyntaxLanguage) -> Icon {
    match lang {
        SyntaxLanguage::Rust => Icon::FileRust,
        SyntaxLanguage::Iney => Icon::FileDiamond,
        SyntaxLanguage::Json => Icon::FileBraces,
        SyntaxLanguage::Toml => Icon::FileSliders,
        SyntaxLanguage::Plain => Icon::FileCode,
    }
}

const STARTER_RUST: &str = r#"//! Native zero-cost Iney Studio demo buffer (Rust)
use iney::prelude::*;

/// Computes perceptual contrast ratio between two OKLCH colors.
pub struct ThemeMetrics {
    pub contrast: f32,
    pub is_accessible: bool,
}

impl ThemeMetrics {
    pub fn evaluate(fg: Color, bg: Color) -> Self {
        let contrast = fg.contrast_ratio(bg);
        Self {
            contrast,
            is_accessible: contrast >= 4.5,
        }
    }
}

pub fn render_workspace(title: &str) -> View {
    // TODO: Try Ctrl+D on `title` to multi-cursor edit every occurrence!
    let heading = title;
    col()
        .w_full()
        .p(16.0)
        .gap(12.0)
        .child(text(heading).font_size(18.0).font_weight(700))
        .child(text(title).font_size(13.0))
}

fn main() {
    let fg = Color::oklch(0.92, 0.015, 255.0);
    let bg = Color::oklch(0.16, 0.015, 255.0);
    let report = ThemeMetrics::evaluate(fg, bg);
    println!("WCAG AA passed: {} ({:.2}:1)", report.is_accessible, report.contrast);
}
"#;

const STARTER_INEY: &str = r#"// Iney DSL screen blueprint — edit live to test inline diagnostics!
col
  w: 100%
  p: 20px
  gap: 14px
  bg: surface

  row
    justify: between
    align: center
    text @t("app.title")
      size: 20px
      weight: 700
    button "Save"
      on_click: save_active

  // Try typing an unknown property like `bogus: 42` to see instant inline warnings!
  col
    p: 14px
    rounded: 12px
    gap: 8px
    text "Zero-cost native compiled DSL"
      size: 13px
"#;

const STARTER_JSON: &str = r#"{
  "editor": {
    "fontFamily": "JetBrains Mono",
    "fontSize": 13.5,
    "tabSize": 4,
    "minimap": true
  },
  "theme": {
    "mode": "dark",
    "accentHue": 255,
    "highContrast": false
  },
  "telemetry": {
    "idleCpuPercent": 0.0,
    "renderer": "Vulkan SDF"
  }
}
"#;

const STARTER_TOML: &str = r#"[package]
name = "iney-studio-sample"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = { path = "../../crates/iney" }

[profile.release]
opt-level = 3
lto = true # compact zero-bloat native binary
"#;
