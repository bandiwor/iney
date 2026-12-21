//! Zero-overhead niche-packed optional math primitives (`OptF32`, `OptPoint`, `OptSize`,
//! `OptColor`, `OptRect`) using IEEE-754 quiet `NaN` as the `None` sentinel.
//!
//! Standard `Option<f32>` (`8 B`), `Option<Point>` (`12 B`), `Option<Size>` (`12 B`),
//! `Option<Color>` (`20 B`), and `Option<Rect>` (`20 B`) carry an extra 4-byte discriminant
//! tag (often padded to +8 B inside 8-byte-aligned structs) because `f32` has no compiler niche.
//! These types reclaim that tag with zero `unsafe`, exact `Option` equality semantics
//! (`NONE == NONE`), and identical register width to their non-optional counterparts.

use core::fmt;

use crate::{Color, Point, Rect, Size};

/// Compact 4-byte `Option<f32>` using quiet `NaN` as `None` (half the size of `Option<f32>`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct OptF32(f32);

impl OptF32 {
    pub const NONE: Self = Self(f32::NAN);

    #[inline]
    #[must_use]
    pub const fn some(value: f32) -> Self {
        if value.is_nan() {
            Self::NONE
        } else {
            Self(value)
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_option(opt: Option<f32>) -> Self {
        match opt {
            Some(v) => Self::some(v),
            None => Self::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn is_some(self) -> bool {
        !self.0.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> Option<f32> {
        if self.0.is_nan() { None } else { Some(self.0) }
    }

    #[inline]
    #[must_use]
    pub const fn unwrap_or(self, default: f32) -> f32 {
        if self.0.is_nan() { default } else { self.0 }
    }

    #[inline]
    pub fn set(&mut self, opt: Option<f32>) {
        *self = Self::from_option(opt);
    }

    #[inline]
    pub fn take(&mut self) -> Option<f32> {
        let prev = self.get();
        *self = Self::NONE;
        prev
    }
}

impl Default for OptF32 {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptF32 {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptF32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl From<Option<f32>> for OptF32 {
    #[inline]
    fn from(opt: Option<f32>) -> Self {
        Self::from_option(opt)
    }
}

impl From<OptF32> for Option<f32> {
    #[inline]
    fn from(opt: OptF32) -> Self {
        opt.get()
    }
}

/// Compact 8-byte `Option<Point>` using `x = NaN` as `None` (saves 4–8 B vs `Option<Point>`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct OptPoint(Point);

impl OptPoint {
    pub const NONE: Self = Self(Point::new(f32::NAN, 0.0));

    #[inline]
    #[must_use]
    pub const fn some(p: Point) -> Self {
        if p.x.is_nan() { Self::NONE } else { Self(p) }
    }

    #[inline]
    #[must_use]
    pub const fn from_option(opt: Option<Point>) -> Self {
        match opt {
            Some(p) => Self::some(p),
            None => Self::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn is_some(self) -> bool {
        !self.0.x.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0.x.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> Option<Point> {
        if self.0.x.is_nan() {
            None
        } else {
            Some(self.0)
        }
    }

    #[inline]
    pub fn set(&mut self, opt: Option<Point>) {
        *self = Self::from_option(opt);
    }

    #[inline]
    pub fn take(&mut self) -> Option<Point> {
        let prev = self.get();
        *self = Self::NONE;
        prev
    }
}

impl Default for OptPoint {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptPoint {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptPoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl From<Option<Point>> for OptPoint {
    #[inline]
    fn from(opt: Option<Point>) -> Self {
        Self::from_option(opt)
    }
}

impl From<OptPoint> for Option<Point> {
    #[inline]
    fn from(opt: OptPoint) -> Self {
        opt.get()
    }
}

/// Compact 8-byte `Option<Size>` using `width = NaN` as `None` (saves 4–8 B vs `Option<Size>`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct OptSize(Size);

impl OptSize {
    pub const NONE: Self = Self(Size::new(f32::NAN, 0.0));

    #[inline]
    #[must_use]
    pub const fn some(s: Size) -> Self {
        if s.width.is_nan() {
            Self::NONE
        } else {
            Self(s)
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_option(opt: Option<Size>) -> Self {
        match opt {
            Some(s) => Self::some(s),
            None => Self::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn is_some(self) -> bool {
        !self.0.width.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0.width.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> Option<Size> {
        if self.0.width.is_nan() {
            None
        } else {
            Some(self.0)
        }
    }

    #[inline]
    pub fn set(&mut self, opt: Option<Size>) {
        *self = Self::from_option(opt);
    }

    #[inline]
    pub fn take(&mut self) -> Option<Size> {
        let prev = self.get();
        *self = Self::NONE;
        prev
    }
}

impl Default for OptSize {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptSize {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl From<Option<Size>> for OptSize {
    #[inline]
    fn from(opt: Option<Size>) -> Self {
        Self::from_option(opt)
    }
}

impl From<OptSize> for Option<Size> {
    #[inline]
    fn from(opt: OptSize) -> Self {
        opt.get()
    }
}

/// Compact 16-byte `Option<Color>` using `r = NaN` as `None` (saves 4–8 B vs `Option<Color>`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct OptColor(Color);

impl OptColor {
    pub const NONE: Self = Self(Color::from_linear(f32::NAN, 0.0, 0.0, 0.0));

    #[inline]
    #[must_use]
    pub const fn some(c: Color) -> Self {
        if c.r.is_nan() { Self::NONE } else { Self(c) }
    }

    #[inline]
    #[must_use]
    pub const fn from_option(opt: Option<Color>) -> Self {
        match opt {
            Some(c) => Self::some(c),
            None => Self::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn is_some(self) -> bool {
        !self.0.r.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0.r.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> Option<Color> {
        if self.0.r.is_nan() {
            None
        } else {
            Some(self.0)
        }
    }

    #[inline]
    pub fn set(&mut self, opt: Option<Color>) {
        *self = Self::from_option(opt);
    }

    #[inline]
    pub fn take(&mut self) -> Option<Color> {
        let prev = self.get();
        *self = Self::NONE;
        prev
    }
}

impl Default for OptColor {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptColor {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl From<Option<Color>> for OptColor {
    #[inline]
    fn from(opt: Option<Color>) -> Self {
        Self::from_option(opt)
    }
}

impl From<OptColor> for Option<Color> {
    #[inline]
    fn from(opt: OptColor) -> Self {
        opt.get()
    }
}

/// Compact 16-byte `Option<Rect>` using `origin.x = NaN` as `None` (saves 4–8 B vs `Option<Rect>`).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct OptRect(Rect);

impl OptRect {
    pub const NONE: Self = Self(Rect::new(f32::NAN, 0.0, 0.0, 0.0));

    #[inline]
    #[must_use]
    pub const fn some(r: Rect) -> Self {
        if r.origin.x.is_nan() {
            Self::NONE
        } else {
            Self(r)
        }
    }

    #[inline]
    #[must_use]
    pub const fn from_option(opt: Option<Rect>) -> Self {
        match opt {
            Some(r) => Self::some(r),
            None => Self::NONE,
        }
    }

    #[inline]
    #[must_use]
    pub const fn is_some(self) -> bool {
        !self.0.origin.x.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0.origin.x.is_nan()
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> Option<Rect> {
        if self.0.origin.x.is_nan() {
            None
        } else {
            Some(self.0)
        }
    }

    #[inline]
    pub fn set(&mut self, opt: Option<Rect>) {
        *self = Self::from_option(opt);
    }

    #[inline]
    pub fn take(&mut self) -> Option<Rect> {
        let prev = self.get();
        *self = Self::NONE;
        prev
    }
}

impl Default for OptRect {
    #[inline]
    fn default() -> Self {
        Self::NONE
    }
}

impl PartialEq for OptRect {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl fmt::Debug for OptRect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

impl From<Option<Rect>> for OptRect {
    #[inline]
    fn from(opt: Option<Rect>) -> Self {
        Self::from_option(opt)
    }
}

impl From<OptRect> for Option<Rect> {
    #[inline]
    fn from(opt: OptRect) -> Self {
        opt.get()
    }
}

const _: () = {
    assert!(size_of::<OptF32>() == size_of::<f32>());
    assert!(size_of::<OptF32>() < size_of::<Option<f32>>());
    assert!(size_of::<OptPoint>() == size_of::<Point>());
    assert!(size_of::<OptPoint>() < size_of::<Option<Point>>());
    assert!(size_of::<OptSize>() == size_of::<Size>());
    assert!(size_of::<OptSize>() < size_of::<Option<Size>>());
    assert!(size_of::<OptColor>() == size_of::<Color>());
    assert!(size_of::<OptColor>() < size_of::<Option<Color>>());
    assert!(size_of::<OptRect>() == size_of::<Rect>());
    assert!(size_of::<OptRect>() < size_of::<Option<Rect>>());
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn niche_opt_types_preserve_exact_option_semantics() {
        assert_eq!(OptF32::NONE, OptF32::default());
        assert_eq!(OptF32::NONE.get(), None);
        assert_eq!(OptF32::some(f32::NAN), OptF32::NONE);
        let mut f = OptF32::some(13.5);
        assert_eq!(f.get(), Some(13.5));
        assert_eq!(f.take(), Some(13.5));
        assert_eq!(f, OptF32::NONE);

        assert_eq!(OptPoint::NONE, OptPoint::NONE);
        let p = Point::new(12.0, -4.5);
        assert_eq!(OptPoint::some(p).get(), Some(p));
        assert_ne!(OptPoint::some(p), OptPoint::NONE);

        assert_eq!(OptSize::NONE, OptSize::NONE);
        let s = Size::new(640.0, 480.0);
        assert_eq!(OptSize::some(s).get(), Some(s));

        assert_eq!(OptColor::NONE, OptColor::NONE);
        assert_eq!(
            OptColor::some(Color::TRANSPARENT).get(),
            Some(Color::TRANSPARENT)
        );
        assert_ne!(OptColor::some(Color::TRANSPARENT), OptColor::NONE);

        assert_eq!(OptRect::NONE, OptRect::NONE);
        let r = Rect::new(1.0, 2.0, 30.0, 40.0);
        let mut or = OptRect::from(Some(r));
        assert_eq!(or.get(), Some(r));
        assert_eq!(or.take(), Some(r));
        assert!(or.is_none());
    }
}
