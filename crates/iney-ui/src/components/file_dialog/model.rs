//! Data types, composable filters (extensions, exact names, globs, custom predicates),
//! directory scanning, and cross-platform quick-places discovery for [`super::file_dialog`].

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// Selection mode controlling whether the dialog picks single/multiple files, folders, both, or a save target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileSelectionMode {
    #[default]
    SingleFile,
    MultipleFiles,
    SingleFolder,
    MultipleFolders,
    FilesAndFolders,
    SaveFile,
}

impl FileSelectionMode {
    #[inline]
    pub const fn allows_multiple(self) -> bool {
        matches!(
            self,
            Self::MultipleFiles | Self::MultipleFolders | Self::FilesAndFolders
        )
    }

    #[inline]
    pub const fn allows_files(self) -> bool {
        matches!(
            self,
            Self::SingleFile | Self::MultipleFiles | Self::FilesAndFolders | Self::SaveFile
        )
    }

    #[inline]
    pub const fn allows_folders(self) -> bool {
        matches!(
            self,
            Self::SingleFolder | Self::MultipleFolders | Self::FilesAndFolders
        )
    }

    #[inline]
    pub const fn is_folder_only(self) -> bool {
        matches!(self, Self::SingleFolder | Self::MultipleFolders)
    }

    #[inline]
    pub const fn is_save(self) -> bool {
        matches!(self, Self::SaveFile)
    }

    pub const fn default_title(self) -> &'static str {
        match self {
            Self::SingleFile => "Open File",
            Self::MultipleFiles => "Open Files",
            Self::SingleFolder => "Select Folder",
            Self::MultipleFolders => "Select Folders",
            Self::FilesAndFolders => "Select Files & Folders",
            Self::SaveFile => "Save File",
        }
    }

    pub const fn default_confirm_label(self) -> &'static str {
        match self {
            Self::SingleFile | Self::MultipleFiles => "Open",
            Self::SingleFolder | Self::MultipleFolders | Self::FilesAndFolders => "Select",
            Self::SaveFile => "Save",
        }
    }
}

/// Column used to sort entries inside a directory listing (folders always stay grouped first).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FileSortKey {
    #[default]
    Name,
    Size,
    Modified,
    Kind,
}

/// Ascending or descending sort direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortOrder {
    #[default]
    Asc,
    Desc,
}

impl SortOrder {
    #[inline]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Single filesystem entry scanned from a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: PathBuf,
    pub name: String,
    pub extension: Option<String>,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_hidden: bool,
    pub size_bytes: u64,
    pub modified_unix_secs: u64,
}

impl FileEntry {
    /// Short uppercase type pill label (`DIR`, `RS`, `PNG`, `FILE`, etc.).
    pub fn kind_badge(&self) -> String {
        if self.is_dir {
            return String::from("DIR");
        }
        if let Some(ext) = &self.extension
            && !ext.is_empty()
        {
            let upper = ext.to_ascii_uppercase();
            if upper.chars().count() <= 5 {
                return upper;
            }
            return upper.chars().take(5).collect();
        }
        String::from("FILE")
    }

    /// Human-readable file size (`1.4 KB`, `52.3 MB`) or `"Folder"` for directories.
    pub fn formatted_size(&self) -> String {
        if self.is_dir {
            return String::from("Folder");
        }
        format_bytes(self.size_bytes)
    }

    /// Compact formatted UTC date (`YYYY-MM-DD`) from Unix epoch seconds.
    pub fn formatted_date(&self) -> String {
        if self.modified_unix_secs == 0 {
            return String::from("—");
        }
        format_unix_date(self.modified_unix_secs)
    }
}

/// Custom predicate callback type for [`FileFilter`].
pub type FilePredicate = Arc<dyn Fn(&FileEntry) -> bool + Send + Sync>;

/// Composable file/folder filter supporting extensions, exact filenames, wildcard globs
/// (`*` and `?`), and arbitrary Rust predicates.
///
/// Matching semantics:
/// - If `extensions`, `exact_names`, and `name_globs` are all empty, every name matches.
/// - Otherwise an entry matches if its name matches **any** extension, exact name, or glob pattern.
/// - If `predicate` is also set, the predicate MUST return `true` as well.
#[derive(Clone)]
pub struct FileFilter {
    pub label: String,
    pub extensions: Vec<String>,
    pub exact_names: Vec<String>,
    pub name_globs: Vec<String>,
    pub case_sensitive: bool,
    pub predicate: Option<FilePredicate>,
}

impl std::fmt::Debug for FileFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileFilter")
            .field("label", &self.label)
            .field("extensions", &self.extensions)
            .field("exact_names", &self.exact_names)
            .field("name_globs", &self.name_globs)
            .field("case_sensitive", &self.case_sensitive)
            .field("has_predicate", &self.predicate.is_some())
            .finish()
    }
}

impl PartialEq for FileFilter {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
            && self.extensions == other.extensions
            && self.exact_names == other.exact_names
            && self.name_globs == other.name_globs
            && self.case_sensitive == other.case_sensitive
            && self.predicate.is_some() == other.predicate.is_some()
    }
}

impl FileFilter {
    /// Creates an empty named filter (matches everything until criteria are added).
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            extensions: Vec::new(),
            exact_names: Vec::new(),
            name_globs: Vec::new(),
            case_sensitive: false,
            predicate: None,
        }
    }

    /// Standard catch-all filter (`"All Files"`).
    pub fn all() -> Self {
        Self::new("All Files")
    }

    /// Matches any file whose extension is in `exts` (case-insensitive, leading `.` optional).
    pub fn extensions<I, S>(label: impl Into<String>, exts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new(label).with_extensions(exts)
    }

    /// Matches specific exact filenames (e.g. `["Cargo.toml", "Makefile", "README.md"]`).
    pub fn exact_names<I, S>(label: impl Into<String>, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new(label).with_exact_names(names)
    }

    /// Matches wildcard filename glob patterns supporting `*` and `?` (e.g. `["test_*.dsl", "*.rs"]`).
    pub fn globs<I, S>(label: impl Into<String>, patterns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self::new(label).with_globs(patterns)
    }

    /// Matches entries satisfying an arbitrary custom Rust predicate.
    pub fn custom(
        label: impl Into<String>,
        pred: impl Fn(&FileEntry) -> bool + Send + Sync + 'static,
    ) -> Self {
        Self::new(label).with_predicate(pred)
    }

    pub fn with_extensions<I, S>(mut self, exts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for e in exts {
            let trimmed = e.as_ref().trim().trim_start_matches('.');
            if !trimmed.is_empty() {
                self.extensions.push(trimmed.to_owned());
            }
        }
        self
    }

    pub fn with_exact_names<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for n in names {
            let trimmed = n.as_ref().trim();
            if !trimmed.is_empty() {
                self.exact_names.push(trimmed.to_owned());
            }
        }
        self
    }

    pub fn with_globs<I, S>(mut self, patterns: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for p in patterns {
            let trimmed = p.as_ref().trim();
            if !trimmed.is_empty() {
                self.name_globs.push(trimmed.to_owned());
            }
        }
        self
    }

    pub const fn case_sensitive(mut self, yes: bool) -> Self {
        self.case_sensitive = yes;
        self
    }

    pub fn with_predicate(
        mut self,
        pred: impl Fn(&FileEntry) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.predicate = Some(Arc::new(pred));
        self
    }

    /// Returns a compact human-readable description for display in the filter selector.
    pub fn display_label(&self) -> String {
        let mut hints: Vec<String> = Vec::new();
        for ext in self.extensions.iter().take(4) {
            hints.push(format!("*.{ext}"));
        }
        if self.extensions.len() > 4 {
            hints.push(String::from("…"));
        }
        for name in self.exact_names.iter().take(2) {
            hints.push(name.clone());
        }
        for glob in self.name_globs.iter().take(2) {
            hints.push(glob.clone());
        }
        if hints.is_empty() {
            self.label.clone()
        } else {
            format!("{} ({})", self.label, hints.join(", "))
        }
    }

    /// Returns the first configured extension (useful for auto-appending extensions in `SaveFile` mode).
    pub fn primary_extension(&self) -> Option<&str> {
        self.extensions.first().map(String::as_str)
    }

    /// Evaluates whether `entry` matches this filter.
    pub fn matches(&self, entry: &FileEntry) -> bool {
        let has_name_rules = !self.extensions.is_empty()
            || !self.exact_names.is_empty()
            || !self.name_globs.is_empty();

        let name_ok = if has_name_rules {
            let ext_ok = entry.extension.as_deref().is_some_and(|ext| {
                self.extensions.iter().any(|wanted| {
                    if self.case_sensitive {
                        ext == wanted
                    } else {
                        ext.eq_ignore_ascii_case(wanted)
                    }
                })
            });
            let exact_ok = self.exact_names.iter().any(|wanted| {
                if self.case_sensitive {
                    entry.name == *wanted
                } else {
                    entry.name.eq_ignore_ascii_case(wanted)
                }
            });
            let glob_ok = self
                .name_globs
                .iter()
                .any(|pat| glob_matches(pat, &entry.name, self.case_sensitive));
            ext_ok || exact_ok || glob_ok
        } else {
            true
        };

        if !name_ok {
            return false;
        }
        self.predicate.as_ref().is_none_or(|pred| pred(entry))
    }
}

/// Pinned quick-access folder displayed in the left sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickPlace {
    pub label: String,
    pub path: PathBuf,
}

/// Full declarative configuration for [`super::file_dialog`].
#[derive(Debug, Clone, PartialEq)]
pub struct FileDialogConfig {
    pub mode: FileSelectionMode,
    pub title: Option<String>,
    pub confirm_label: Option<String>,
    pub initial_dir: Option<PathBuf>,
    pub default_file_name: String,
    pub filters: Vec<FileFilter>,
    pub initial_filter_index: usize,
    pub show_hidden: bool,
    pub allow_create_folder: bool,
    /// When `true`, confirming with an empty selection picks `current_dir` (always enabled for
    /// folder-picker & mixed modes; opt-in for file pickers like IDE open dialogs).
    pub allow_empty_dir_confirm: bool,
    pub custom_places: Vec<QuickPlace>,
}

impl Default for FileDialogConfig {
    fn default() -> Self {
        Self::new(FileSelectionMode::SingleFile)
    }
}

impl FileDialogConfig {
    pub fn new(mode: FileSelectionMode) -> Self {
        Self {
            mode,
            title: None,
            confirm_label: None,
            initial_dir: None,
            default_file_name: String::new(),
            filters: Vec::new(),
            initial_filter_index: 0,
            show_hidden: false,
            allow_create_folder: matches!(
                mode,
                FileSelectionMode::SaveFile
                    | FileSelectionMode::SingleFolder
                    | FileSelectionMode::MultipleFolders
            ),
            allow_empty_dir_confirm: matches!(
                mode,
                FileSelectionMode::SingleFolder
                    | FileSelectionMode::MultipleFolders
                    | FileSelectionMode::FilesAndFolders
            ),
            custom_places: Vec::new(),
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn confirm_label(mut self, label: impl Into<String>) -> Self {
        self.confirm_label = Some(label.into());
        self
    }

    pub fn initial_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.initial_dir = Some(dir.into());
        self
    }

    pub fn default_file_name(mut self, name: impl Into<String>) -> Self {
        self.default_file_name = name.into();
        self
    }

    pub fn filter(mut self, filter: FileFilter) -> Self {
        self.filters.push(filter);
        self
    }

    pub fn filters(mut self, filters: impl IntoIterator<Item = FileFilter>) -> Self {
        self.filters.extend(filters);
        self
    }

    pub const fn initial_filter(mut self, index: usize) -> Self {
        self.initial_filter_index = index;
        self
    }

    pub const fn show_hidden(mut self, show: bool) -> Self {
        self.show_hidden = show;
        self
    }

    pub const fn allow_create_folder(mut self, allow: bool) -> Self {
        self.allow_create_folder = allow;
        self
    }

    pub const fn allow_empty_dir_confirm(mut self, allow: bool) -> Self {
        self.allow_empty_dir_confirm = allow;
        self
    }

    pub fn place(mut self, label: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        self.custom_places.push(QuickPlace {
            label: label.into(),
            path: path.into(),
        });
        self
    }

    pub fn resolved_title(&self) -> &str {
        self.title
            .as_deref()
            .unwrap_or_else(|| self.mode.default_title())
    }

    pub fn resolved_confirm_label(&self) -> &str {
        self.confirm_label
            .as_deref()
            .unwrap_or_else(|| self.mode.default_confirm_label())
    }

    pub fn resolved_initial_dir(&self) -> PathBuf {
        if let Some(dir) = &self.initial_dir
            && dir.is_dir()
        {
            return dir.clone();
        }
        std::env::current_dir()
            .ok()
            .filter(|d| d.is_dir())
            .or_else(home_dir)
            .unwrap_or_else(|| PathBuf::from("/"))
    }

    /// Returns effective filter list (always at least `FileFilter::all()`).
    pub fn resolved_filters(&self) -> Vec<FileFilter> {
        if self.filters.is_empty() {
            vec![FileFilter::all()]
        } else {
            self.filters.clone()
        }
    }
}

/// Outcome emitted when the user confirms or cancels [`super::file_dialog`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileDialogResult {
    Selected(Vec<PathBuf>),
    Cancelled,
}

/// Linear-time wildcard glob matcher supporting `*` (0+ chars) and `?` (any 1 char).
pub fn glob_matches(pattern: &str, text: &str, case_sensitive: bool) -> bool {
    let pat_chars: Vec<char> = if case_sensitive {
        pattern.chars().collect()
    } else {
        pattern.chars().flat_map(char::to_lowercase).collect()
    };
    let input_chars: Vec<char> = if case_sensitive {
        text.chars().collect()
    } else {
        text.chars().flat_map(char::to_lowercase).collect()
    };

    let (mut p_idx, mut c_idx) = (0_usize, 0_usize);
    let mut star_pat: Option<usize> = None;
    let mut star_match = 0_usize;

    while c_idx < input_chars.len() {
        if p_idx < pat_chars.len()
            && (pat_chars[p_idx] == '?' || pat_chars[p_idx] == input_chars[c_idx])
        {
            p_idx += 1;
            c_idx += 1;
        } else if p_idx < pat_chars.len() && pat_chars[p_idx] == '*' {
            star_pat = Some(p_idx);
            star_match = c_idx;
            p_idx += 1;
        } else if let Some(sp) = star_pat {
            p_idx = sp + 1;
            star_match += 1;
            c_idx = star_match;
        } else {
            return false;
        }
    }
    while p_idx < pat_chars.len() && pat_chars[p_idx] == '*' {
        p_idx += 1;
    }
    p_idx == pat_chars.len()
}

/// Reads directory entries using pure `std::fs`, returning `(entries, optional_error)`.
pub fn scan_directory(dir: &Path) -> Result<Vec<FileEntry>, String> {
    let read_dir =
        std::fs::read_dir(dir).map_err(|e| format!("Cannot open {}: {e}", dir.display()))?;
    let mut entries = Vec::with_capacity(64);

    for item in read_dir.flatten() {
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let is_hidden = name.starts_with('.');
        // Query symlink metadata once; only issue a second `stat` syscall when the entry is actually a symlink.
        let symlink_meta = item.metadata().ok();
        let is_symlink = symlink_meta
            .as_ref()
            .is_some_and(|m| m.file_type().is_symlink());
        let follow_meta = if is_symlink {
            std::fs::metadata(&path).ok()
        } else {
            None
        };
        let meta = follow_meta.as_ref().or(symlink_meta.as_ref());
        let is_dir = meta.is_some_and(std::fs::Metadata::is_dir);
        let size_bytes = if is_dir {
            0
        } else {
            meta.map_or(0, std::fs::Metadata::len)
        };
        let modified_unix_secs = meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let extension = if is_dir {
            None
        } else {
            Path::new(&name)
                .extension()
                .map(|e| e.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
        };

        entries.push(FileEntry {
            path,
            name,
            extension,
            is_dir,
            is_symlink,
            is_hidden,
            size_bytes,
            modified_unix_secs,
        });
    }
    Ok(entries)
}

/// Sorts entries keeping directories cleanly grouped ahead of files.
pub fn sort_entries(entries: &mut [FileEntry], key: FileSortKey, order: SortOrder) {
    entries.sort_unstable_by(|a, b| {
        // Directories always appear first for predictable desktop file-manager scanning.
        let dir_ord = b.is_dir.cmp(&a.is_dir);
        if dir_ord != Ordering::Equal {
            return dir_ord;
        }
        let primary = match key {
            FileSortKey::Name => cmp_ascii_ci(&a.name, &b.name),
            FileSortKey::Size => a
                .size_bytes
                .cmp(&b.size_bytes)
                .then_with(|| cmp_ascii_ci(&a.name, &b.name)),
            FileSortKey::Modified => a
                .modified_unix_secs
                .cmp(&b.modified_unix_secs)
                .then_with(|| cmp_ascii_ci(&a.name, &b.name)),
            FileSortKey::Kind => cmp_ascii_ci(
                a.extension.as_deref().unwrap_or(""),
                b.extension.as_deref().unwrap_or(""),
            )
            .then_with(|| cmp_ascii_ci(&a.name, &b.name)),
        };
        match order {
            SortOrder::Asc => primary,
            SortOrder::Desc => primary.reverse(),
        }
    });
}

fn cmp_ascii_ci(a: &str, b: &str) -> Ordering {
    for (ca, cb) in a.bytes().zip(b.bytes()) {
        let ord = ca.to_ascii_lowercase().cmp(&cb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Discovers standard user places (Home, Desktop, Documents, Downloads, Pictures, Music, Videos, Root).
pub fn discover_quick_places(custom: &[QuickPlace]) -> Vec<QuickPlace> {
    let mut places: Vec<QuickPlace> = Vec::with_capacity(10);
    let mut push_unique = |label: &str, path: PathBuf| {
        if path.is_dir() && !places.iter().any(|p| p.path == path || p.label == label) {
            places.push(QuickPlace {
                label: label.to_owned(),
                path,
            });
        }
    };

    for cp in custom {
        push_unique(&cp.label, cp.path.clone());
    }
    if let Ok(cwd) = std::env::current_dir() {
        push_unique("Workspace", cwd);
    }
    if let Some(home) = home_dir() {
        push_unique("Home", home.clone());
        for sub in [
            "Desktop",
            "Documents",
            "Downloads",
            "Pictures",
            "Music",
            "Videos",
        ] {
            push_unique(sub, home.join(sub));
        }
    }
    push_unique("Root /", PathBuf::from("/"));
    places
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Formats byte count cleanly (`420 B`, `14.2 KB`, `3.8 MB`, `1.25 GB`).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Converts Unix epoch seconds to `YYYY-MM-DD` (Howard Hinnant's civil-from-days algorithm, zero deps).
fn format_unix_date(secs: u64) -> String {
    let _ = SystemTime::UNIX_EPOCH;
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}
