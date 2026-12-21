//! Starter project sample buffers pre-loaded into Iney Studio.

pub const STARTER_RUST: &str = r#"//! Native zero-cost Iney Studio demo buffer (Rust)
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

pub const STARTER_INEY: &str = r#"// Iney DSL screen blueprint — edit live to test inline diagnostics!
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

pub const STARTER_JSON: &str = r#"{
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

pub const STARTER_TOML: &str = r#"[package]
name = "iney-studio-sample"
version = "0.1.0"
edition = "2024"

[dependencies]
iney = { path = "../../crates/iney" }

[profile.release]
opt-level = 3
lto = true # compact zero-bloat native binary
"#;
