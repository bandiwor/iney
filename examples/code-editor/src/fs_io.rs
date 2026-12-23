//! Crash-safe atomic file persistence and bounded recursive workspace directory scanning.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use iney::prelude::*;

const MAX_FILE_MIB: u64 = 256;
pub const MAX_FILE_BYTES: u64 = MAX_FILE_MIB * 1024 * 1024;
const MAX_SEARCH_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_SCAN_DEPTH: usize = 32;
const MAX_SEARCH_DEPTH: usize = 32;
pub const MAX_TREE_ENTRIES: usize = 25_000;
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

/// Reads a UTF-8 text file from disk with a generous 256 MiB safety cap so accidental huge binary
/// blobs fail cleanly instead of exhausting RAM.
pub fn read_text_file(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("not a regular file: {}", path.display()));
    }
    if meta.len() > MAX_FILE_BYTES {
        return Err(format!(
            "file exceeds {MAX_FILE_MIB} MiB limit ({} bytes): {}",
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
    let canonical_root = normalize_path(root);
    let mut out = Vec::new();
    walk_search_dir(&canonical_root, 0, max_files, &mut out);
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
    dirs.sort_by_cached_key(|a| a.0.to_lowercase());
    files.sort_by_cached_key(|a| a.0.to_lowercase());

    for (_, path) in files {
        if out.len() >= max_files {
            return;
        }
        // `dir` is already canonical and `ft.is_file()` does not follow symlinks, so `path` is
        // already normalized without an extra `canonicalize()` syscall per file.
        out.push(path);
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
    dirs.sort_by_cached_key(|a| a.0.to_lowercase());
    files.sort_by_cached_key(|a| a.0.to_lowercase());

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

fn validate_entry_name(name: &str) -> Result<&str, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(String::from("name cannot be empty"));
    }
    if trimmed == "." || trimmed == ".." || trimmed.contains('/') || trimmed.contains('\\') {
        return Err(String::from("name cannot contain path separators"));
    }
    Ok(trimmed)
}

/// Renames a file or folder inside its current parent directory without overwriting an existing entry.
pub fn rename_entry(from: &Path, new_name: &str) -> Result<PathBuf, String> {
    let clean = validate_entry_name(new_name)?;
    let parent = from
        .parent()
        .ok_or_else(|| format!("cannot rename root path: {}", from.display()))?;
    let dest = parent.join(clean);
    if dest == from {
        return Ok(normalize_path(&dest));
    }
    if dest.exists() {
        return Err(format!("target already exists: {}", dest.display()));
    }
    fs::rename(from, &dest).map_err(|e| format!("{}: {e}", from.display()))?;
    Ok(normalize_path(&dest))
}

/// Creates a sibling duplicate of file `src` (`foo.rs` -> `foo_copy.rs`, `foo_copy2.rs`, ...).
pub fn duplicate_file(src: &Path) -> Result<PathBuf, String> {
    if !src.is_file() {
        return Err(format!("not a regular file: {}", src.display()));
    }
    let parent = src
        .parent()
        .ok_or_else(|| format!("missing parent directory for {}", src.display()))?;
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("copy");
    let ext = src.extension().and_then(|e| e.to_str());

    let mut dest = PathBuf::new();
    for idx in 1..=999_u32 {
        let candidate_name = match (idx, ext) {
            (1, Some(e)) => format!("{stem}_copy.{e}"),
            (1, None) => format!("{stem}_copy"),
            (n, Some(e)) => format!("{stem}_copy{n}.{e}"),
            (n, None) => format!("{stem}_copy{n}"),
        };
        let candidate = parent.join(candidate_name);
        if !candidate.exists() {
            dest = candidate;
            break;
        }
    }
    if dest.as_os_str().is_empty() {
        return Err(String::from("failed to pick unique duplicate file name"));
    }
    fs::copy(src, &dest).map_err(|e| format!("{}: {e}", src.display()))?;
    Ok(normalize_path(&dest))
}

/// Permanently removes a file or folder recursively from disk.
pub fn delete_entry(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// Creates a new empty file `name` inside `dir` (refusing to overwrite existing files).
pub fn create_empty_file(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let clean = validate_entry_name(name)?;
    let dest = dir.join(clean);
    if dest.exists() {
        return Err(format!("already exists: {}", dest.display()));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&dest)
        .map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(normalize_path(&dest))
}

/// Creates a new subdirectory `name` inside `dir`.
pub fn create_subdirectory(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let clean = validate_entry_name(name)?;
    let dest = dir.join(clean);
    if dest.exists() {
        return Err(format!("already exists: {}", dest.display()));
    }
    fs::create_dir(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(normalize_path(&dest))
}
