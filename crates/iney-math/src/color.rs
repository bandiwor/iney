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

#[allow(clippy::excessive_precision)]
const SRGB_TO_LINEAR_U8: [f32; 256] = [
    0.0_f32,
    0.000_303_526_99_f32,
    0.000_607_054_f32,
    0.000_910_581_f32,
    0.001_214_108_f32,
    0.001_517_635_f32,
    0.001_821_162_f32,
    0.002_124_688_8_f32,
    0.002_428_216_f32,
    0.002_731_742_8_f32,
    0.003_035_27_f32,
    0.003_346_535_8_f32,
    0.003_676_507_4_f32,
    0.004_024_717_f32,
    0.004_391_442_f32,
    0.004_776_953_3_f32,
    0.005_181_516_5_f32,
    0.005_605_391_7_f32,
    0.006_048_833_f32,
    0.006_512_090_6_f32,
    0.006_995_41_f32,
    0.007_499_032_f32,
    0.008_023_193_f32,
    0.008_568_126_f32,
    0.009_134_059_f32,
    0.009_721_218_f32,
    0.010_329_823_f32,
    0.010_960_094_f32,
    0.011_612_245_f32,
    0.012_286_488_f32,
    0.012_983_032_5_f32,
    0.013_702_083_f32,
    0.014_443_844_f32,
    0.015_208_514_f32,
    0.015_996_294_f32,
    0.016_807_375_f32,
    0.017_641_954_f32,
    0.018_500_22_f32,
    0.019_382_361_f32,
    0.020_288_562_f32,
    0.021_219_01_f32,
    0.022_173_885_f32,
    0.023_153_367_f32,
    0.024_157_632_f32,
    0.025_186_859_f32,
    0.026_241_222_f32,
    0.027_320_892_f32,
    0.028_426_04_f32,
    0.029_556_835_f32,
    0.030_713_445_f32,
    0.031_896_032_f32,
    0.033_104_766_f32,
    0.034_339_808_f32,
    0.035_601_314_f32,
    0.036_889_45_f32,
    0.038_204_372_f32,
    0.039_546_236_f32,
    0.040_915_2_f32,
    0.042_311_41_f32,
    0.043_735_03_f32,
    0.045_186_203_f32,
    0.046_665_087_f32,
    0.048_171_826_f32,
    0.049_706_567_f32,
    0.051_269_457_f32,
    0.052_860_647_f32,
    0.054_480_277_f32,
    0.056_128_49_f32,
    0.057_805_43_f32,
    0.059_511_237_f32,
    0.061_246_052_f32,
    0.063_010_015_f32,
    0.064_803_265_f32,
    0.066_625_94_f32,
    0.068_478_17_f32,
    0.070_360_094_f32,
    0.072_271_854_f32,
    0.074_213_57_f32,
    0.076_185_38_f32,
    0.078_187_42_f32,
    0.080_219_82_f32,
    0.082_282_71_f32,
    0.084_376_21_f32,
    0.086_500_46_f32,
    0.088_655_584_f32,
    0.090_841_71_f32,
    0.093_058_966_f32,
    0.095_307_47_f32,
    0.097_587_35_f32,
    0.099_898_726_f32,
    0.102_241_73_f32,
    0.104_616_486_f32,
    0.107_023_105_f32,
    0.109_461_71_f32,
    0.111_932_43_f32,
    0.114_435_375_f32,
    0.116_970_666_f32,
    0.119_538_426_f32,
    0.122_138_776_f32,
    0.124_771_82_f32,
    0.127_437_68_f32,
    0.130_136_47_f32,
    0.132_868_32_f32,
    0.135_633_33_f32,
    0.138_431_61_f32,
    0.141_263_29_f32,
    0.144_128_47_f32,
    0.147_027_27_f32,
    0.149_959_79_f32,
    0.152_926_15_f32,
    0.155_926_47_f32,
    0.158_960_83_f32,
    0.162_029_37_f32,
    0.165_132_2_f32,
    0.168_269_4_f32,
    0.171_441_11_f32,
    0.174_647_4_f32,
    0.177_888_42_f32,
    0.181_164_25_f32,
    0.184_474_99_f32,
    0.187_820_78_f32,
    0.191_201_69_f32,
    0.194_617_84_f32,
    0.198_069_32_f32,
    0.201_556_25_f32,
    0.205_078_74_f32,
    0.208_636_87_f32,
    0.212_230_76_f32,
    0.215_860_5_f32,
    0.219_526_2_f32,
    0.223_227_96_f32,
    0.226_965_87_f32,
    0.230_740_06_f32,
    0.234_550_58_f32,
    0.238_397_57_f32,
    0.242_281_12_f32,
    0.246_201_32_f32,
    0.250_158_28_f32,
    0.254_152_09_f32,
    0.258_182_85_f32,
    0.262_250_66_f32,
    0.266_355_6_f32,
    0.270_497_8_f32,
    0.274_677_3_f32,
    0.278_894_28_f32,
    0.283_148_74_f32,
    0.287_440_84_f32,
    0.291_770_64_f32,
    0.296_138_26_f32,
    0.300_543_79_f32,
    0.304_987_3_f32,
    0.309_468_92_f32,
    0.313_988_72_f32,
    0.318_546_77_f32,
    0.323_143_2_f32,
    0.327_778_1_f32,
    0.332_451_52_f32,
    0.337_163_63_f32,
    0.341_914_42_f32,
    0.346_704_07_f32,
    0.351_532_6_f32,
    0.356_400_13_f32,
    0.361_306_8_f32,
    0.366_252_6_f32,
    0.371_237_7_f32,
    0.376_262_13_f32,
    0.381_326_02_f32,
    0.386_429_43_f32,
    0.391_572_48_f32,
    0.396_755_22_f32,
    0.401_977_78_f32,
    0.407_240_2_f32,
    0.412_542_6_f32,
    0.417_885_07_f32,
    0.423_267_66_f32,
    0.428_690_5_f32,
    0.434_153_65_f32,
    0.439_657_18_f32,
    0.445_201_2_f32,
    0.450_785_8_f32,
    0.456_411_03_f32,
    0.462_077_f32,
    0.467_783_8_f32,
    0.473_531_5_f32,
    0.479_320_17_f32,
    0.485_149_95_f32,
    0.491_020_86_f32,
    0.496_932_98_f32,
    0.502_886_5_f32,
    0.508_881_33_f32,
    0.514_917_7_f32,
    0.520_995_56_f32,
    0.527_115_1_f32,
    0.533_276_4_f32,
    0.539_479_5_f32,
    0.545_724_45_f32,
    0.552_011_43_f32,
    0.558_340_4_f32,
    0.564_711_5_f32,
    0.571_124_85_f32,
    0.577_580_45_f32,
    0.584_078_43_f32,
    0.590_618_85_f32,
    0.597_201_76_f32,
    0.603_827_36_f32,
    0.610_495_57_f32,
    0.617_206_6_f32,
    0.623_960_4_f32,
    0.630_757_15_f32,
    0.637_596_85_f32,
    0.644_479_7_f32,
    0.651_405_63_f32,
    0.658_374_85_f32,
    0.665_387_3_f32,
    0.672_443_15_f32,
    0.679_542_5_f32,
    0.686_685_3_f32,
    0.693_871_74_f32,
    0.701_101_9_f32,
    0.708_375_75_f32,
    0.715_693_5_f32,
    0.723_055_1_f32,
    0.730_460_76_f32,
    0.737_910_4_f32,
    0.745_404_2_f32,
    0.752_942_2_f32,
    0.760_524_5_f32,
    0.768_151_16_f32,
    0.775_822_2_f32,
    0.783_537_8_f32,
    0.791_297_9_f32,
    0.799_102_7_f32,
    0.806_952_24_f32,
    0.814_846_6_f32,
    0.822_785_74_f32,
    0.830_769_9_f32,
    0.838_799_f32,
    0.846_873_2_f32,
    0.854_992_6_f32,
    0.863_157_2_f32,
    0.871_367_1_f32,
    0.879_622_4_f32,
    0.887_923_1_f32,
    0.896_269_4_f32,
    0.904_661_2_f32,
    0.913_098_63_f32,
    0.921_581_86_f32,
    0.930_110_9_f32,
    0.938_685_7_f32,
    0.947_306_5_f32,
    0.955_973_3_f32,
    0.964_686_3_f32,
    0.973_445_3_f32,
    0.982_250_6_f32,
    0.991_102_1_f32,
    1.0_f32,
];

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
    pub const fn from_rgba8(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: SRGB_TO_LINEAR_U8[r as usize],
            g: SRGB_TO_LINEAR_U8[g as usize],
            b: SRGB_TO_LINEAR_U8[b as usize],
            a: (a as f32) * (1.0 / 255.0),
        }
    }

    #[inline]
    pub const fn from_rgb8(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: SRGB_TO_LINEAR_U8[r as usize],
            g: SRGB_TO_LINEAR_U8[g as usize],
            b: SRGB_TO_LINEAR_U8[b as usize],
            a: 1.0,
        }
    }

    /// Parses a `0xRRGGBB` integer into an opaque `Color`.
    #[inline]
    pub const fn from_hex(rgb: u32) -> Self {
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
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return other;
        }
        let a = self.to_oklab();
        let b = other.to_oklab();
        a.lerp(b, t).to_color_gamut_mapped()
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

    /// Linearly interpolates two `OKLab` colors without recomputing `to_oklab()`.
    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            l: self.l + (other.l - self.l) * t,
            a: self.a + (other.a - self.a) * t,
            b: self.b + (other.b - self.b) * t,
            alpha: self.alpha + (other.alpha - self.alpha) * t,
        }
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
        Self::gamut_map_out_of_gamut(clamped_l, self.a, self.b, self.alpha)
    }

    #[cold]
    #[inline(never)]
    fn gamut_map_out_of_gamut(clamped_l: f32, ok_a: f32, ok_b: f32, alpha: f32) -> Color {
        let dl = 0.396_337_78 * ok_a + 0.215_803_76 * ok_b;
        let dm = -0.105_561_346 * ok_a - 0.063_854_17 * ok_b;
        let ds = -0.089_484_18 * ok_a - 1.291_485_5 * ok_b;
        let alpha_c = alpha.clamp(0.0, 1.0);
        let eval = |scale: f32| {
            let l_ = clamped_l + dl * scale;
            let m_ = clamped_l + dm * scale;
            let s_ = clamped_l + ds * scale;
            let lc = l_ * l_ * l_;
            let mc = m_ * m_ * m_;
            let sc = s_ * s_ * s_;
            Color {
                r: 4.076_741_7 * lc - 3.307_711_6 * mc + 0.230_969_94 * sc,
                g: -1.268_438 * lc + 2.609_757_4 * mc - 0.341_319_38 * sc,
                b: -0.004_196_086_3 * lc - 0.703_418_6 * mc + 1.707_614_7 * sc,
                a: alpha_c,
            }
        };
        let mut lo = 0.0_f32;
        let mut hi = 1.0_f32;
        for _ in 0..12 {
            let mid = f32::midpoint(lo, hi);
            if eval(mid).is_in_srgb_gamut() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let mapped = eval(lo);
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
