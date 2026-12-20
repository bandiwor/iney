//! Bespoke component library built purely on `iney::core` + `iney::component` + `iney::ui!`
//! without depending on `iney-ui`.

use iney::prelude::*;

/// Custom brand design tokens provided via scoped DI (`provide_context`).
#[derive(Debug, Clone, Copy)]
pub struct BrandPalette {
    pub canvas: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub border: Color,
    pub ink: Color,
    pub ink_muted: Color,
    pub accent: Color,
    pub accent_ink: Color,
    pub danger: Color,
}

impl BrandPalette {
    pub fn midnight() -> Self {
        Self {
            canvas: Color::from_hex(0x000b_0f17),
            surface: Color::from_hex(0x0013_1b29),
            surface_hover: Color::from_hex(0x001c_273b),
            border: Color::from_hex(0x0029_3852),
            ink: Color::from_hex(0x00f8_fafc),
            ink_muted: Color::from_hex(0x0094_a3b8),
            accent: Color::from_hex(0x0006_b6d4),
            accent_ink: Color::from_hex(0x0008_121c),
            danger: Color::from_hex(0x00f4_3f5e),
        }
    }

    pub fn paper() -> Self {
        Self {
            canvas: Color::from_hex(0x00f4_f6fa),
            surface: Color::from_hex(0x00ff_ffff),
            surface_hover: Color::from_hex(0x00ea_eff7),
            border: Color::from_hex(0x00cb_d5e1),
            ink: Color::from_hex(0x000f_172a),
            ink_muted: Color::from_hex(0x0047_5569),
            accent: Color::from_hex(0x0002_84c7),
            accent_ink: Color::WHITE,
            danger: Color::from_hex(0x00e1_1d48),
        }
    }
}

/// Reactive brand theme handle stored in scoped context (`use_context::<BrandTheme>()`).
#[derive(Debug, Clone, Copy)]
pub struct BrandTheme(pub Signal<BrandPalette>);

impl BrandTheme {
    pub fn new(initial: BrandPalette) -> Self {
        Self(create_signal(initial))
    }

    #[inline]
    pub fn get(self) -> BrandPalette {
        self.0.get()
    }
}

/// Bespoke surface panel supporting a named `slot header` and default `children`.
#[component]
pub fn SurfacePanel(
    title: impl Into<String>,
    #[prop(default = 12.0_f32)] radius: f32,
    header: Option<View>,
    children: Vec<View>,
) -> View {
    let theme = use_context::<BrandTheme>();
    let heading = title.into();

    let mut header_row = ui! {
        row(w = 100%, align = center, justify = between, gap = 8px)
            text(heading, font_size = 15px, font_weight = 700, color = @theme.get().ink)
    };
    if let Some(h) = header {
        header_row = header_row.child(h);
    }

    let mut panel = ui! {
        col(
            w = 100%,
            padding = 14px,
            gap = 10px,
            rounded = radius,
            bg = @theme.get().surface,
            border = @(1px, theme.get().border)
        )
            @view header_row
    };
    for child in children {
        panel = panel.child(child);
    }
    panel
}

/// Bespoke action button with zero `iney-ui` code.
#[component]
pub fn BrandButton(
    label: impl Into<String>,
    #[prop(default = true)] primary: bool,
    on_click: Option<Box<dyn Fn()>>,
) -> View {
    let theme = use_context::<BrandTheme>();
    let label_str = label.into();
    let aria = label_str.clone();

    let mut btn = ui! {
        row(
            padding = (7px, 14px),
            rounded = 8px,
            align = center,
            justify = center,
            cursor = pointer,
            role = button,
            focusable = true,
            aria_label = aria,
            bg = @if primary { theme.get().accent } else { theme.get().surface_hover },
            hover_bg = @if primary { theme.get().accent.with_alpha(0.88) } else { theme.get().border },
            border = @(1px, if primary { theme.get().accent } else { theme.get().border })
        )
            text(
                label_str,
                font_size = 13px,
                font_weight = 650,
                text_wrap = nowrap,
                color = @if primary { theme.get().accent_ink } else { theme.get().ink }
            )
    };
    if let Some(cb) = on_click {
        btn = btn.on_click(cb);
    }
    btn
}

/// Bespoke validated input built directly atop `iney::core::FieldValidation` (`:user-invalid`).
#[component]
pub fn ValidatedInput(
    placeholder: impl Into<String>,
    value: Signal<String>,
    validation: FieldValidation,
) -> View {
    let theme = use_context::<BrandTheme>();
    let val_blur = validation.clone();
    let val_border = validation.clone();
    let val_err = validation.clone();
    let val_vis = validation;

    ui! {
        col(w = 100%, gap = 4px)
            text_input(
                placeholder.into(),
                w = 100%,
                padding = (8px, 10px),
                rounded = 8px,
                font_size = 13px,
                color = @theme.get().ink,
                bg = @theme.get().canvas,
                border = @(1.5px, if val_border.is_invalid() { theme.get().danger } else { theme.get().border }),
                @change(v) = value.set(v.to_owned()),
                @blur = val_blur.mark_blurred()
            )
            text(
                @val_err.visible_error().unwrap_or_default(),
                font_size = 11.5px,
                color = @theme.get().danger,
                visible = @val_vis.is_invalid()
            )
    }
}
