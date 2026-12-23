//! Typed message interpolation arguments ([`ArgValue`], [`Args`], and [`crate::i18n_args!`]).

use std::borrow::Cow;

use crate::plural::PluralOperands;

/// Exact IEEE 754 `f64` value of `2^63` (the exclusive upper bound for lossless `i64` conversion).
pub(super) const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;

/// Typed interpolation argument passed when formatting a localized message.
#[derive(Debug, Clone, PartialEq)]
pub enum ArgValue<'a> {
    Str(Cow<'a, str>),
    Int(i64),
    Uint(u64),
    Float(f64),
    Bool(bool),
}

impl ArgValue<'_> {
    pub fn as_str(&self) -> Cow<'_, str> {
        match self {
            Self::Str(s) => Cow::Borrowed(s.as_ref()),
            Self::Int(v) => Cow::Owned(v.to_string()),
            Self::Uint(v) => Cow::Owned(v.to_string()),
            Self::Float(v) => Cow::Owned(v.to_string()),
            Self::Bool(v) => Cow::Borrowed(if *v { "true" } else { "false" }),
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Uint(v) => i64::try_from(*v).ok(),
            Self::Float(v) if v.is_finite() => Some(*v as i64),
            Self::Str(s) => s.trim().parse::<i64>().ok(),
            Self::Float(_) | Self::Bool(_) => None,
        }
    }

    /// Returns an exact integer value only when the argument has zero fractional part
    /// (used for ICU exact `=N` plural matching so `0.5` never matches `=0`).
    pub fn as_exact_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Uint(v) => i64::try_from(*v).ok(),
            Self::Float(v)
                if v.is_finite()
                    && v.fract() == 0.0
                    && *v >= i64::MIN as f64
                    && *v < TWO_POW_63 =>
            {
                Some(*v as i64)
            }
            Self::Str(s) => {
                let trimmed = s.trim();
                if let Ok(iv) = trimmed.parse::<i64>() {
                    Some(iv)
                } else if let Ok(fv) = trimmed.parse::<f64>()
                    && fv.is_finite()
                    && fv.fract() == 0.0
                    && fv >= i64::MIN as f64
                    && fv < TWO_POW_63
                {
                    Some(fv as i64)
                } else {
                    None
                }
            }
            Self::Float(_) | Self::Bool(_) => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(v) => Some(*v),
            Self::Int(v) if *v >= 0 => Some(*v as u64),
            Self::Float(v) if v.is_finite() && *v >= 0.0 => Some(*v as u64),
            Self::Str(s) => s.trim().parse::<u64>().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Int(v) => Some(*v as f64),
            Self::Uint(v) => Some(*v as f64),
            Self::Float(v) => Some(*v),
            Self::Str(s) => s.trim().parse::<f64>().ok(),
            Self::Bool(_) => None,
        }
    }

    pub fn to_plural_operands(&self) -> PluralOperands {
        match self {
            Self::Int(v) => PluralOperands::from_i64(*v),
            Self::Uint(v) => PluralOperands::from_u64(*v),
            Self::Float(v) => PluralOperands::from_f64(*v),
            Self::Str(s) => {
                PluralOperands::from_decimal_str(s).unwrap_or_else(|| PluralOperands::from_u64(0))
            }
            Self::Bool(b) => PluralOperands::from_u64(u64::from(*b)),
        }
    }
}

impl<'a> From<&'a str> for ArgValue<'a> {
    fn from(v: &'a str) -> Self {
        Self::Str(Cow::Borrowed(v))
    }
}

impl<'a> From<&'a String> for ArgValue<'a> {
    fn from(v: &'a String) -> Self {
        Self::Str(Cow::Borrowed(v.as_str()))
    }
}

impl From<String> for ArgValue<'_> {
    fn from(v: String) -> Self {
        Self::Str(Cow::Owned(v))
    }
}

impl<'a> From<Cow<'a, str>> for ArgValue<'a> {
    fn from(v: Cow<'a, str>) -> Self {
        Self::Str(v)
    }
}

impl From<i32> for ArgValue<'_> {
    fn from(v: i32) -> Self {
        Self::Int(i64::from(v))
    }
}

impl From<i64> for ArgValue<'_> {
    fn from(v: i64) -> Self {
        Self::Int(v)
    }
}

impl From<isize> for ArgValue<'_> {
    fn from(v: isize) -> Self {
        Self::Int(v as i64)
    }
}

impl From<u32> for ArgValue<'_> {
    fn from(v: u32) -> Self {
        Self::Uint(u64::from(v))
    }
}

impl From<u64> for ArgValue<'_> {
    fn from(v: u64) -> Self {
        Self::Uint(v)
    }
}

impl From<usize> for ArgValue<'_> {
    fn from(v: usize) -> Self {
        Self::Uint(v as u64)
    }
}

impl From<f32> for ArgValue<'_> {
    fn from(v: f32) -> Self {
        Self::Float(f64::from(v))
    }
}

impl From<f64> for ArgValue<'_> {
    fn from(v: f64) -> Self {
        Self::Float(v)
    }
}

impl From<bool> for ArgValue<'_> {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

/// Compact named argument list for message formatting (zero hashing overhead).
#[derive(Debug, Clone, Default)]
pub struct Args<'a> {
    entries: Vec<(&'a str, ArgValue<'a>)>,
}

impl<'a> Args<'a> {
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn with_capacity(cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(cap),
        }
    }

    pub fn with(mut self, key: &'a str, value: impl Into<ArgValue<'a>>) -> Self {
        self.set(key, value);
        self
    }

    pub fn set(&mut self, key: &'a str, value: impl Into<ArgValue<'a>>) {
        let val = value.into();
        if let Some((_, existing)) = self.entries.iter_mut().find(|(k, _)| *k == key) {
            *existing = val;
        } else {
            self.entries.push((key, val));
        }
    }

    pub fn get(&self, key: &str) -> Option<&ArgValue<'a>> {
        self.entries.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Ergonomic macro for constructing [`Args`] cleanly:
/// `i18n_args!("name" => "Кира", "count" => 5)`.
#[macro_export]
macro_rules! i18n_args {
    () => {
        $crate::Args::new()
    };
    ($($k:expr => $v:expr),+ $(,)?) => {{
        let cap = 0_usize $(+ { let _ = $k; 1_usize })+;
        let mut _args = $crate::Args::with_capacity(cap);
        $(
            _args.set($k, $v);
        )+
        _args
    }};
}
