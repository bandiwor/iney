//! Core geometry, affine transforms, and perceptual color math (`OKLab` / `OKLCH`) for `iney`.
//!
//! Zero external dependencies. Designed for linear-light rendering and WCAG contrast guarantees.

pub mod color;
pub mod geom;

pub use color::{Color, Oklab, Oklch};
pub use geom::{Corners, Edges, Point, Rect, Size, Transform2D, Vec2};
