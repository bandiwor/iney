//! Distribution profile builder (`cargo build --profile dist`) and binary-size budget reporter.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Output metadata reported after building a `--profile dist` binary.
#[derive(Debug, Clone)]
pub struct DistBuildReport {
    pub binary_path: PathBuf,
    pub size_bytes: u64,
}

impl DistBuildReport {
    #[must_use]
    pub fn size_mib(&self) -> f64 {
        (self.size_bytes as f64) / (1024.0 * 1024.0)
    }
}

/// Runs `cargo build --profile dist` in `manifest_dir` (for optional `bin_name`) and measures the
/// resulting stripped binary size.
pub fn build_dist_profile(
    manifest_dir: &Path,
    bin_name: Option<&str>,
) -> io::Result<DistBuildReport> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(manifest_dir)
        .arg("build")
        .arg("--profile")
        .arg("dist");
    if let Some(bin) = bin_name {
        cmd.arg("--bin").arg(bin);
    }
    let status = cmd.status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "cargo build --profile dist failed with status {status}"
        )));
    }

    let target_dir = manifest_dir.join("target/dist");
    let binary_path = if let Some(bin) = bin_name {
        let exe_suffix = if cfg!(target_os = "windows") {
            ".exe"
        } else {
            ""
        };
        target_dir.join(format!("{bin}{exe_suffix}"))
    } else {
        target_dir
    };
    let size_bytes = std::fs::metadata(&binary_path).map_or(0, |m| m.len());
    Ok(DistBuildReport {
        binary_path,
        size_bytes,
    })
}
