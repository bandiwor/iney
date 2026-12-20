//! Crash-safe atomic file persistence (`write -> fsync -> atomic rename`).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Flush durability mode for atomic file writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Durability {
    /// Calls `File::sync_all()` before renaming — survives abrupt power loss without partial files.
    #[default]
    Strict,
    /// Skips explicit `fsync`, relying on OS page cache + atomic `rename()` (faster for caches).
    Fast,
}

fn next_tmp_entropy(salt: usize) -> u64 {
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x517C_C1B7_2722_0A95, |d| d.as_nanos() as u64);
    let mut z = nanos
        ^ seq.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (u64::from(std::process::id()).rotate_left(17))
        ^ (salt as u64).rotate_left(31);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

fn create_exclusive_temp_file(path: &Path) -> io::Result<(PathBuf, File)> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("storage");

    for attempt in 0..32_usize {
        let token = next_tmp_entropy(attempt ^ (path.as_os_str().len()));
        let tmp_name = format!(".{file_name}.tmp-{}-{token:016x}", std::process::id());
        let tmp_path = path.with_file_name(tmp_name);
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&tmp_path) {
            Ok(file) => return Ok((tmp_path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create unique temporary file after 32 attempts",
    ))
}

/// Atomically replaces `path` with `bytes`, creating missing parent directories automatically.
///
/// Writes to an exclusively created sibling temporary file (`O_CREAT | O_EXCL`, owner-only `0600`
/// on Unix, never following pre-existing symlinks) so `fs::rename` is guaranteed same-filesystem
/// atomic on POSIX and Windows.
pub fn write_atomic(path: &Path, bytes: &[u8], durability: Durability) -> io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let (tmp_path, mut file) = create_exclusive_temp_file(path)?;

    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        if matches!(durability, Durability::Strict) {
            file.sync_all()?;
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
    Ok(())
}

/// Reads a file if it exists, returning `Ok(None)` when `ErrorKind::NotFound`.
pub fn read_opt(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads a file if it exists while strictly enforcing a `max_bytes` size limit (checking metadata
/// first and capping reads via `Read::take(max_bytes + 1)` against TOCTOU file growth).
pub fn read_opt_bounded(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if meta.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "file {} exceeds maximum allowed size ({} > {max_bytes} bytes)",
                path.display(),
                meta.len()
            ),
        ));
    }
    let prealloc = usize::try_from(meta.len().min(64 * 1024)).unwrap_or(0);
    let mut buf = Vec::with_capacity(prealloc);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "file {} grew past maximum allowed size ({max_bytes} bytes)",
                path.display()
            ),
        ));
    }
    Ok(Some(buf))
}
