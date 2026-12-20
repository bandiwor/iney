//! Cross-platform standard application directories (XDG Linux, macOS, Windows, Android, portable).

use std::path::{Path, PathBuf};

/// Standard per-application directories resolved without external dependencies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub app_id: String,
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub state_dir: PathBuf,
}

impl AppDirs {
    /// Resolves OS-standard directories for `app_id` (e.g. `"iney-chat"` or `"dev.iney.app"`).
    ///
    /// - **Linux:** follows XDG Base Directory Specification (`$XDG_CONFIG_HOME`, `$XDG_DATA_HOME`,
    ///   `$XDG_CACHE_HOME`, `$XDG_STATE_HOME`, falling back to `$HOME/.config`, `.local/share`, etc.)
    /// - **Android:** honors `$INEY_ANDROID_DATA_DIR` / `$ANDROID_DATA` app sandbox roots
    /// - **macOS:** `~/Library/Application Support/<app>` and `~/Library/Caches/<app>`
    /// - **Windows:** `%APPDATA%\<app>` and `%LOCALAPPDATA%\<app>\Cache`
    pub fn for_app(app_id: impl Into<String>) -> Self {
        let app_id = sanitize_app_id(&app_id.into());

        // Android / embedded explicit sandbox root override.
        if let Some(android_root) = env_path("INEY_ANDROID_DATA_DIR") {
            return Self::in_root_with_id(app_id, &android_root);
        }

        #[cfg(target_os = "macos")]
        {
            let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
            let app_support = home
                .join("Library")
                .join("Application Support")
                .join(&app_id);
            let cache = home.join("Library").join("Caches").join(&app_id);
            Self {
                app_id,
                config_dir: app_support.join("config"),
                data_dir: app_support.join("data"),
                cache_dir: cache,
                state_dir: app_support.join("state"),
            }
        }

        #[cfg(target_os = "windows")]
        {
            let roaming = env_path("APPDATA")
                .or_else(home_dir)
                .unwrap_or_else(|| PathBuf::from("."));
            let local = env_path("LOCALAPPDATA").unwrap_or_else(|| roaming.clone());
            Self {
                app_id: app_id.clone(),
                config_dir: roaming.join(&app_id).join("config"),
                data_dir: local.join(&app_id).join("data"),
                cache_dir: local.join(&app_id).join("cache"),
                state_dir: local.join(&app_id).join("state"),
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let home = home_dir().unwrap_or_else(|| PathBuf::from("."));
            let config_base = env_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
            let data_base =
                env_path("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local").join("share"));
            let cache_base = env_path("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"));
            let state_base =
                env_path("XDG_STATE_HOME").unwrap_or_else(|| home.join(".local").join("state"));

            Self {
                config_dir: config_base.join(&app_id),
                data_dir: data_base.join(&app_id),
                cache_dir: cache_base.join(&app_id),
                state_dir: state_base.join(&app_id),
                app_id,
            }
        }
    }

    /// Places all directories inside a single custom `root` folder (ideal for portable apps & tests).
    pub fn in_root(root: impl AsRef<Path>) -> Self {
        Self::in_root_with_id(String::from("app"), root.as_ref())
    }

    fn in_root_with_id(app_id: String, root: &Path) -> Self {
        Self {
            app_id,
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            cache_dir: root.join("cache"),
            state_dir: root.join("state"),
        }
    }

    /// Ensures all four directories exist on disk (`create_dir_all`).
    pub fn ensure_all(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.config_dir)?;
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.cache_dir)?;
        std::fs::create_dir_all(&self.state_dir)?;
        Ok(())
    }

    pub fn config_file(&self, name: &str) -> PathBuf {
        self.config_dir.join(name)
    }

    pub fn data_file(&self, name: &str) -> PathBuf {
        self.data_dir.join(name)
    }

    pub fn state_file(&self, name: &str) -> PathBuf {
        self.state_dir.join(name)
    }
}

fn env_path(var: &str) -> Option<PathBuf> {
    let val = std::env::var_os(var)?;
    if val.is_empty() {
        return None;
    }
    Some(PathBuf::from(val))
}

fn home_dir() -> Option<PathBuf> {
    env_path("HOME").or_else(|| env_path("USERPROFILE"))
}

fn sanitize_app_id(raw: &str) -> String {
    let cleaned: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        String::from("iney-app")
    } else {
        cleaned
    }
}
