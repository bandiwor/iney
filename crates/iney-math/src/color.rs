use core::f32::consts::TAU;

/// RGBA color stored in **linear sRGB** space (`[0.0, 1.0]` for SDR, `> 1.0` allowed for HDR).
///
/// Linear storage ensures physically accurate alpha compositing, anti-aliasing, and GPU shading
/// without gamma-darkening artifacts.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// Perceptual `OKLab` color representation (`L` in `[0, 1]`, `a` and `b` chromaticity, `alpha`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
    pub alpha: f32,
}

/// Cylindrical `OKLCH` perceptual color (`L` lightness, `C` chroma, `H` hue in degrees `[0, 360)`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h_deg: f32,
    pub alpha: f32,
}

#[inline]
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

#[inline]
pub fn linear_to_srgb(c: f32) -> f32 {
    let clamped = c.max(0.0);
    if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    }
}

impl Color {
    pub const TRANSPARENT: Self = Self::from_linear(0.0, 0.0, 0.0, 0.0);
    pub const BLACK: Self = Self::from_linear(0.0, 0.0, 0.0, 1.0);
    pub const WHITE: Self = Self::from_linear(1.0, 1.0, 1.0, 1.0);

    #[inline]
    pub const fn from_linear(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    /// Creates a linear `Color` from gamma-encoded sRGB floats `[0.0, 1.0]`.
    #[inline]
    pub fn from_srgb(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r: srgb_to_linear(r),
            g: srgb_to_linear(g),
            b: srgb_to_linear(b),
            a: a.clamp(0.0, 1.0),
        }
    }

    #[inline]
    pub fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self::from_srgb(
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
            f32::from(a) / 255.0,
        )
    }

    #[inline]
    pub fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self::from_rgba8(r, g, b, 255)
    }

    /// Parses a `0xRRGGBB` integer into an opaque `Color`.
    #[inline]
    pub fn from_hex(rgb: u32) -> Self {
        let r = ((rgb >> 16) & 0xff) as u8;
        let g = ((rgb >> 8) & 0xff) as u8;
        let b = (rgb & 0xff) as u8;
        Self::from_rgb8(r, g, b)
    }

    /// Constructs a gamut-mapped sRGB color from perceptual `OKLCH`.
    #[inline]
    pub fn oklch(l: f32, c: f32, h_deg: f32) -> Self {
        Oklch::new(l, c, h_deg, 1.0).to_color_gamut_mapped()
    }

    /// Constructs a gamut-mapped sRGB color from perceptual `OKLCH` with alpha.
    #[inline]
    pub fn oklcha(l: f32, c: f32, h_deg: f32, alpha: f32) -> Self {
        Oklch::new(l, c, h_deg, alpha).to_color_gamut_mapped()
    }

    #[inline]
    pub const fn with_alpha(self, a: f32) -> Self {
        Self { a, ..self }
    }

    #[inline]
    pub fn multiply_alpha(self, factor: f32) -> Self {
        Self {
            a: (self.a * factor).clamp(0.0, 1.0),
            ..self
        }
    }

    #[inline]
    pub fn to_linear_array(self) -> [f32; 4] {
        [self.r, self.g, self.b, self.a]
    }

    /// Returns premultiplied linear RGBA suitable for GPU vertex/instance buffers.
    #[inline]
    pub fn to_premultiplied_linear(self) -> [f32; 4] {
        [self.r * self.a, self.g * self.a, self.b * self.a, self.a]
    }

    /// Converts to gamma-encoded sRGB `[r, g, b, a]` bytes.
    #[inline]
    pub fn to_rgba8(self) -> [u8; 4] {
        let to_u8 = |x: f32| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        [
            to_u8(linear_to_srgb(self.r)),
            to_u8(linear_to_srgb(self.g)),
            to_u8(linear_to_srgb(self.b)),
            to_u8(self.a),
        ]
    }

    /// Converts to `OKLab` using Björn Ottosson's reference matrices.
    #[inline]
    pub fn to_oklab(self) -> Oklab {
        let l = (0.412_221_46 * self.r + 0.536_332_55 * self.g + 0.051_445_995 * self.b).cbrt();
        let m = (0.211_903_5 * self.r + 0.680_699_5 * self.g + 0.107_396_96 * self.b).cbrt();
        let s = (0.088_302_46 * self.r + 0.281_718_85 * self.g + 0.629_978_7 * self.b).cbrt();

        Oklab {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
            alpha: self.a,
        }
    }

    #[inline]
    pub fn to_oklch(self) -> Oklch {
        self.to_oklab().to_oklch()
    }

    /// Perceptually uniform mix in **`OKLab`** (safe with neutral whites/blacks — no hue collapse).
    #[inline]
    pub fn mix_oklab(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let a = self.to_oklab();
        let b = other.to_oklab();
        Oklab {
            l: a.l + (b.l - a.l) * t,
            a: a.a + (b.a - a.a) * t,
            b: a.b + (b.b - a.b) * t,
            alpha: a.alpha + (b.alpha - a.alpha) * t,
        }
        .to_color_gamut_mapped()
    }

    /// Porter-Duff source-over compositing of `self` (foreground) over `backdrop` in linear space.
    #[inline]
    pub fn over(self, backdrop: Self) -> Self {
        let inv_a = 1.0 - self.a;
        let out_a = self.a + backdrop.a * inv_a;
        if out_a <= 1e-6 {
            return Self::TRANSPARENT;
        }
        Self {
            r: (self.r * self.a + backdrop.r * backdrop.a * inv_a) / out_a,
            g: (self.g * self.a + backdrop.g * backdrop.a * inv_a) / out_a,
            b: (self.b * self.a + backdrop.b * backdrop.a * inv_a) / out_a,
            a: out_a,
        }
    }

    /// WCAG 2.1 relative luminance (already in linear sRGB!).
    #[inline]
    pub fn relative_luminance(self) -> f32 {
        0.2126 * self.r.clamp(0.0, 1.0)
            + 0.7152 * self.g.clamp(0.0, 1.0)
            + 0.0722 * self.b.clamp(0.0, 1.0)
    }

    /// WCAG 2.1 contrast ratio in `[1.0, 21.0]`.
    /// If `self` is semi-transparent, composites it over `background` first.
    #[inline]
    pub fn contrast_ratio(self, background: Self) -> f32 {
        let fg = if self.a < 1.0 {
            self.over(background)
        } else {
            self
        };
        let l1 = fg.relative_luminance();
        let l2 = background.relative_luminance();
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    /// WCAG AA normal text minimum (`>= 4.5:1`).
    #[inline]
    pub fn meets_wcag_aa_text(self, background: Self) -> bool {
        self.contrast_ratio(background) >= 4.5
    }

    /// WCAG AA UI component / icon / large text minimum (`>= 3.0:1`).
    #[inline]
    pub fn meets_wcag_aa_ui(self, background: Self) -> bool {
        self.contrast_ratio(background) >= 3.0
    }

    #[inline]
    fn is_in_srgb_gamut(self) -> bool {
        const EPS: f32 = 1e-4;
        self.r >= -EPS
            && self.r <= 1.0 + EPS
            && self.g >= -EPS
            && self.g <= 1.0 + EPS
            && self.b >= -EPS
            && self.b <= 1.0 + EPS
    }
}

impl Oklab {
    #[inline]
    pub const fn new(l: f32, a: f32, b: f32, alpha: f32) -> Self {
        Self { l, a, b, alpha }
    }

    #[inline]
    pub fn to_oklch(self) -> Oklch {
        let c = (self.a * self.a + self.b * self.b).sqrt();
        let h_deg = if c < 1e-6 {
            0.0
        } else {
            self.b.atan2(self.a).rem_euclid(TAU).to_degrees()
        };
        Oklch {
            l: self.l,
            c,
            h_deg,
            alpha: self.alpha,
        }
    }

    /// Unclamped conversion to linear sRGB.
    #[inline]
    pub fn to_color_unclamped(self) -> Color {
        let l_ = self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b;
        let m_ = self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b;
        let s_ = self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b;

        let l = l_ * l_ * l_;
        let m = m_ * m_ * m_;
        let s = s_ * s_ * s_;

        Color {
            r: 4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            g: -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            b: -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
            a: self.alpha.clamp(0.0, 1.0),
        }
    }

    /// Converts to sRGB with binary-search chroma reduction so lightness and hue are preserved
    /// when mapping out-of-gamut colors into sRGB.
    #[inline]
    pub fn to_color_gamut_mapped(self) -> Color {
        let clamped_l = self.l.clamp(0.0, 1.0);
        let candidate = Self {
            l: clamped_l,
            ..self
        };
        let raw = candidate.to_color_unclamped();
        if raw.is_in_srgb_gamut() {
            return Color::from_linear(
                raw.r.clamp(0.0, 1.0),
                raw.g.clamp(0.0, 1.0),
                raw.b.clamp(0.0, 1.0),
                raw.a,
            );
        }

        let mut lo = 0.0_f32;
        let mut hi = 1.0_f32;
        for _ in 0..12 {
            let mid = f32::midpoint(lo, hi);
            let test = Self {
                l: clamped_l,
                a: self.a * mid,
                b: self.b * mid,
                alpha: self.alpha,
            }
            .to_color_unclamped();
            if test.is_in_srgb_gamut() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let mapped = Self {
            l: clamped_l,
            a: self.a * lo,
            b: self.b * lo,
            alpha: self.alpha,
        }
        .to_color_unclamped();
        Color::from_linear(
            mapped.r.clamp(0.0, 1.0),
            mapped.g.clamp(0.0, 1.0),
            mapped.b.clamp(0.0, 1.0),
            mapped.a,
        )
    }
}

impl Oklch {
    #[inline]
    pub const fn new(l: f32, c: f32, h_deg: f32, alpha: f32) -> Self {
        Self { l, c, h_deg, alpha }
    }

    #[inline]
    pub fn to_oklab(self) -> Oklab {
        let rad = self.h_deg.to_radians();
        let (s, c) = rad.sin_cos();
        Oklab {
            l: self.l,
            a: self.c * c,
            b: self.c * s,
            alpha: self.alpha,
        }
    }

    #[inline]
    pub fn to_color_gamut_mapped(self) -> Color {
        self.to_oklab().to_color_gamut_mapped()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_roundtrip_accuracy() {
        let samples = [
            Color::from_hex(0x0025_63EB),
            Color::from_hex(0x0010_B981),
            Color::from_hex(0x00F5_9E0B),
            Color::from_hex(0x0018_181B),
            Color::WHITE,
            Color::BLACK,
        ];
        for c in samples {
            let back = c.to_oklab().to_color_gamut_mapped();
            assert!(
                (c.r - back.r).abs() < 1e-3,
                "r mismatch for {c:?}: {back:?}"
            );
            assert!(
                (c.g - back.g).abs() < 1e-3,
                "g mismatch for {c:?}: {back:?}"
            );
            assert!(
                (c.b - back.b).abs() < 1e-3,
                "b mismatch for {c:?}: {back:?}"
            );
        }
    }

    #[test]
    fn gamut_mapping_keeps_valid_srgb() {
        // Intentionally huge chroma outside sRGB gamut.
        let c = Color::oklch(0.72, 0.45, 145.0);
        assert!((0.0..=1.0).contains(&c.r));
        assert!((0.0..=1.0).contains(&c.g));
        assert!((0.0..=1.0).contains(&c.b));
    }

    #[test]
    fn wcag_contrast_ratios() {
        let ratio = Color::WHITE.contrast_ratio(Color::BLACK);
        assert!((ratio - 21.0).abs() < 0.01);
        assert!(Color::WHITE.meets_wcag_aa_text(Color::BLACK));
        assert!(!Color::from_hex(0x0077_7777).meets_wcag_aa_text(Color::WHITE));
    }

    #[test]
    fn oklab_neutral_mix_stays_neutral() {
        let mid = Color::BLACK.mix_oklab(Color::WHITE, 0.5);
        assert!((mid.r - mid.g).abs() < 1e-3);
        assert!((mid.g - mid.b).abs() < 1e-3);
    }
}
