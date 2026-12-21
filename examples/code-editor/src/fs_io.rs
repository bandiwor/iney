//! Crash-safe atomic file persistence and bounded recursive workspace directory scanning.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use iney::prelude::*;

const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SCAN_DEPTH: usize = 5;
const MAX_SEARCH_DEPTH: usize = 10;
const MAX_TREE_ENTRIES: usize = 600;
const SKIPPED_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    "target",
    "node_modules",
    "dist",
    "build",
    "__pycache__",
];

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Reads a UTF-8 text file from disk with a generous 16 MiB safety cap so accidental binary files
/// fail cleanly instead of freezing the UI.
pub fn read_text_file(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "file exceeds 16 MiB limit ({} bytes): {}",
            meta.len(),
            path.display()
        ));
    }
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    String::from_utf8(bytes).map_err(|_| format!("binary or non-UTF-8 file: {}", path.display()))
}

/// Atomically writes `content` to `path` via a sibling temporary file + `sync_all()` + `rename`,
/// ensuring interrupted or out-of-space writes never truncate or corrupt the original file.
pub fn atomic_write_file(path: &Path, content: &str) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;

    let existing_perms = fs::metadata(path).ok().map(|m| m.permissions());
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("buffer");
    let pid = std::process::id();

    let mut tmp_path = PathBuf::new();
    let mut tmp_file = None;
    for _ in 0..16 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.iney-tmp-{pid}-{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => {
                tmp_path = candidate;
                tmp_file = Some(f);
                break;
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }

    let mut file = tmp_file.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to allocate temporary save file",
        )
    })?;

    let write_res = (|| -> io::Result<()> {
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        if let Some(perms) = existing_perms {
            let _ = fs::set_permissions(&tmp_path, perms);
        }
        Ok(())
    })();

    drop(file);
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    // Best-effort parent directory sync on Unix for crash durability after rename.
    #[cfg(unix)]
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }

    Ok(())
}

/// Normalizes a filesystem path into a stable buffer key (canonicalizing when possible).
pub fn normalize_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        }
    })
}

/// Formats `path` relative to `root` when inside the workspace folder, or its full path otherwise.
pub fn display_rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map_or_else(|_| path.display().to_string(), |p| p.display().to_string())
}

/// Recursively collects regular non-hidden text-candidate files under `root` for workspace search,
/// skipping build/VCS folders and files larger than 2 MiB.
pub fn walk_workspace_files(root: &Path, max_files: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    walk_search_dir(root, 0, max_files, &mut out);
    out
}

fn walk_search_dir(dir: &Path, depth: usize, max_files: usize, out: &mut Vec<PathBuf>) {
    if depth >= MAX_SEARCH_DEPTH || out.len() >= max_files {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            if !SKIPPED_DIRS.contains(&name.as_str()) {
                dirs.push((name, path));
            }
        } else if ft.is_file()
            && entry
                .metadata()
                .is_ok_and(|m| m.len() <= MAX_SEARCH_FILE_BYTES)
        {
            files.push((name, path));
        }
    }
    dirs.sort_by_key(|a| a.0.to_lowercase());
    files.sort_by_key(|a| a.0.to_lowercase());

    for (_, path) in files {
        if out.len() >= max_files {
            return;
        }
        out.push(normalize_path(&path));
    }
    for (_, path) in dirs {
        if out.len() >= max_files {
            return;
        }
        walk_search_dir(&path, depth + 1, max_files, out);
    }
}

/// Scans `root` recursively (skipping build/VCS folders and hidden directories) into a crisp
/// Explorer [`TreeNode`] hierarchy ready for lazy on-click file opening.
pub fn scan_workspace_tree(root: &Path) -> (String, Vec<TreeNode>) {
    let root_id = format!("dir:{}", root.display());
    let root_label = root
        .file_name()
        .and_then(|s| s.to_str())
        .map_or_else(|| root.display().to_string(), ToOwned::to_owned);
    let mut budget = MAX_TREE_ENTRIES;
    let children = scan_dir_children(root, 0, &mut budget);
    let count = children.len();
    let root_node = TreeNode::branch(root_id.clone(), root_label, children)
        .vector_icon(Icon::Files)
        .badge(format!("{count}"));
    (root_id, vec![root_node])
}

fn scan_dir_children(dir: &Path, depth: usize, budget: &mut usize) -> Vec<TreeNode> {
    if depth >= MAX_SCAN_DEPTH || *budget == 0 {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            if SKIPPED_DIRS.contains(&name.as_str()) {
                continue;
            }
            dirs.push((name, path));
        } else if ft.is_file() {
            files.push((name, path));
        }
    }
    dirs.sort_by_key(|a| a.0.to_lowercase());
    files.sort_by_key(|a| a.0.to_lowercase());

    let mut out = Vec::with_capacity(dirs.len() + files.len());
    for (name, path) in dirs {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let sub = scan_dir_children(&path, depth + 1, budget);
        let id = format!("dir:{}", path.display());
        out.push(TreeNode::branch(id, name, sub).vector_icon(Icon::Folder));
    }
    for (name, path) in files {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let lang = SyntaxLanguage::from_path(&name);
        let id = path.to_string_lossy().into_owned();
        let mut node = TreeNode::leaf(id, name).vector_icon(vector_icon_for_lang(lang));
        if lang != SyntaxLanguage::Plain {
            node = node.badge(lang.label());
        }
        out.push(node);
    }
    out
}

pub const fn vector_icon_for_lang(lang: SyntaxLanguage) -> Icon {
    match lang {
        SyntaxLanguage::Rust => Icon::FileRust,
        SyntaxLanguage::C | SyntaxLanguage::Plain => Icon::FileCode,
        SyntaxLanguage::Iney => Icon::FileDiamond,
        SyntaxLanguage::Json => Icon::FileBraces,
        SyntaxLanguage::Toml => Icon::FileSliders,
    }
}
