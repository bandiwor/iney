//! Project scaffolding generator for `iney new <name> --template <minimal|desktop-dsl|custom-ui|media>`.

use std::io;
use std::path::{Path, PathBuf};

/// Supported starter project templates corresponding to `iney`'s progressive abstraction tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectTemplate {
    /// Core-only Tier 4 (`default-features = false`): minimal window + pure Rust layout.
    Minimal,
    /// Tier 1 quick-start: `.iney` screens + JSON i18n + router + `Shell::desktop()`.
    DesktopDsl,
    /// Tier 3 custom design system (`default-features = false, features = ["dsl"]`, zero `iney-ui`).
    CustomUi,
    /// Full multimedia app (`features = ["full"]`: audio + video + streaming canvas).
    Media,
}

impl ProjectTemplate {
    pub fn parse(raw: &str) -> io::Result<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "minimal" => Ok(Self::Minimal),
            "desktop-dsl" | "dsl" | "desktop" => Ok(Self::DesktopDsl),
            "custom-ui" | "custom" => Ok(Self::CustomUi),
            "media" => Ok(Self::Media),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "unknown template '{other}' (expected: minimal, desktop-dsl, custom-ui, media)"
                ),
            )),
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::DesktopDsl => "desktop-dsl",
            Self::CustomUi => "custom-ui",
            Self::Media => "media",
        }
    }
}

/// Validates a Cargo crate / directory name strictly against traversal and invalid characters.
pub fn validate_project_name(name: &str) -> io::Result<()> {
    if name.is_empty()
        || name.len() > 64
        || name.starts_with('-')
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid project name '{name}': use lowercase ASCII [a-z0-9_-]"),
        ));
    }
    Ok(())
}

/// Generates a clean, ready-to-build `iney` starter project under `parent_dir/<name>`.
pub fn scaffold_project(
    parent_dir: &Path,
    name: &str,
    template: ProjectTemplate,
) -> io::Result<PathBuf> {
    validate_project_name(name)?;
    let root = parent_dir.join(name);
    if root.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("target directory already exists: {}", root.display()),
        ));
    }
    std::fs::create_dir_all(root.join("src"))?;

    let app_id = format!("dev.example.{}", name.replace('-', "_"));
    let (cargo_toml, main_rs) = match template {
        ProjectTemplate::Minimal => (
            format!(
                r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = {{ version = "0.1", default-features = false }}
"#
            ),
            format!(
                r#"use iney::prelude::*;

fn main() -> iney::Result<()> {{
    App::new("{app_id}")
        .title("{name}")
        .size(720.0, 480.0)
        .run_view(|_| {{
            col()
                .w_full()
                .h_full()
                .p(24.0)
                .gap(12.0)
                .bg(Color::from_hex(0x0010_141E))
                .child(text("Hello from minimal Iney!"))
        }})
}}
"#
            ),
        ),
        ProjectTemplate::DesktopDsl => {
            std::fs::create_dir_all(root.join("src/ui"))?;
            std::fs::create_dir_all(root.join("locales"))?;
            std::fs::write(
                root.join("locales/en-US.json"),
                "{\n  \"home.title\": \"Welcome to Iney\",\n  \"home.subtitle\": \"Native-first, 0% idle CPU\",\n  \"nav.settings\": \"Settings\",\n  \"nav.home\": \"Back Home\"\n}\n",
            )?;
            std::fs::write(
                root.join("locales/ru-RU.json"),
                "{\n  \"home.title\": \"Добро пожаловать в Iney\",\n  \"home.subtitle\": \"Нативный UI, 0% CPU в простое\",\n  \"nav.settings\": \"Настройки\",\n  \"nav.home\": \"На главную\"\n}\n",
            )?;
            std::fs::write(
                root.join("src/ui/home.iney"),
                "col\n  w: 100%\n  h: 100%\n  p: 24px\n  gap: 12px\n  text @t(\"home.title\")\n  text @t(\"home.subtitle\")\n  button @t(\"nav.settings\")\n    @nav: \"/settings\"\n",
            )?;
            std::fs::write(
                root.join("src/ui/settings.iney"),
                "col\n  w: 100%\n  h: 100%\n  p: 24px\n  gap: 12px\n  text @t(\"nav.settings\")\n  button @t(\"nav.home\")\n    @nav: \"/\"\n",
            )?;
            (
                format!(
                    r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = "0.1"
"#
                ),
                format!(
                    r#"use iney::prelude::*;

fn main() -> iney::Result<()> {{
    App::new("{app_id}")
        .title("{name}")
        .size(900.0, 600.0)
        .theme(ThemeMode::System)
        .catalog(include_locales!("locales/", default = "en-US"))
        .storage_auto()
        .routes(|r| {{
            r.screen("home", "/", || include_ui!("ui/home.iney"))
                .screen("settings", "/settings", || include_ui!("ui/settings.iney"))
                .fallback("home")
        }})
        .shell(Shell::desktop())
        .run()
}}
"#
                ),
            )
        }
        ProjectTemplate::CustomUi => (
            format!(
                r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = {{ version = "0.1", default-features = false, features = ["dsl"] }}
"#
            ),
            format!(
                r#"use iney::prelude::*;

#[iney::component]
fn BrandPill(label: String) -> View {{
    row()
        .px(14.0)
        .py(8.0)
        .rounded(999.0)
        .bg(Color::oklch(0.55, 0.16, 250.0))
        .child(text(label))
}}

fn main() -> iney::Result<()> {{
    App::new("{app_id}")
        .title("{name}")
        .size(840.0, 560.0)
        .run_view(|_| {{
            col()
                .w_full()
                .h_full()
                .p(24.0)
                .gap(12.0)
                .bg(Color::from_hex(0x000F_121A))
                .component(BrandPill {{ label: "Custom Design System (Zero iney-ui)".into() }})
        }})
}}
"#
            ),
        ),
        ProjectTemplate::Media => (
            format!(
                r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = {{ version = "0.1", features = ["full"] }}
"#
            ),
            format!(
                r#"use iney::prelude::*;
use iney::video::probe_capabilities;

fn main() -> iney::Result<()> {{
    let caps = probe_capabilities();
    App::new("{app_id}")
        .title("{name}")
        .size(960.0, 620.0)
        .theme(ThemeMode::Dark)
        .shell(Shell::desktop())
        .run_view(move |_| {{
            col()
                .w_full()
                .h_full()
                .p(24.0)
                .gap(12.0)
                .child(text(format!("VA-API available: {{}}", caps.vaapi_available)))
                .child(text(format!("dav1d version: {{:?}}", caps.dav1d_version)))
        }})
}}
"#
            ),
        ),
    };

    std::fs::write(root.join("Cargo.toml"), cargo_toml)?;
    std::fs::write(root.join("src/main.rs"), main_rs)?;
    Ok(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffolds_all_four_templates_and_rejects_path_traversal() {
        assert!(validate_project_name("../evil").is_err());
        assert!(validate_project_name("BadName").is_err());

        let base = std::env::temp_dir().join(format!("iney_cli_scaffold_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("mkdir");

        for (name, tpl) in [
            ("demo-min", ProjectTemplate::Minimal),
            ("demo-dsl", ProjectTemplate::DesktopDsl),
            ("demo-custom", ProjectTemplate::CustomUi),
            ("demo-media", ProjectTemplate::Media),
        ] {
            let dir = scaffold_project(&base, name, tpl).expect("scaffold");
            assert!(dir.join("Cargo.toml").exists());
            assert!(dir.join("src/main.rs").exists());
            if tpl == ProjectTemplate::DesktopDsl {
                assert!(dir.join("locales/en-US.json").exists());
                assert!(dir.join("src/ui/home.iney").exists());
            }
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
