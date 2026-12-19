//! Compact zero-dependency 2D vector path builder & anti-aliased scanline rasterizer
//! for crisp SVG icons and animated Lottie/TGS vector stickers.

use iney_math::{Color, Point};

/// Vector path command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo(Point),
    LineTo(Point),
    QuadTo(Point, Point),
    CubicTo(Point, Point, Point),
    Close,
}

/// Reusable 2D vector path.
#[derive(Debug, Clone, Default)]
pub struct VectorPath {
    pub commands: Vec<PathCmd>,
}

impl VectorPath {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn move_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.commands.push(PathCmd::MoveTo(Point::new(x, y)));
        self
    }

    pub fn line_to(&mut self, x: f32, y: f32) -> &mut Self {
        self.commands.push(PathCmd::LineTo(Point::new(x, y)));
        self
    }

    pub fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) -> &mut Self {
        self.commands
            .push(PathCmd::QuadTo(Point::new(cx, cy), Point::new(x, y)));
        self
    }

    pub fn cubic_to(
        &mut self,
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    ) -> &mut Self {
        self.commands.push(PathCmd::CubicTo(
            Point::new(c1x, c1y),
            Point::new(c2x, c2y),
            Point::new(x, y),
        ));
        self
    }

    pub fn close(&mut self) -> &mut Self {
        self.commands.push(PathCmd::Close);
        self
    }

    /// Flattens curves into line segments suitable for fast scanline rasterization.
    fn flatten(&self, scale: f32) -> Vec<(Point, Point)> {
        let mut edges = Vec::new();
        let mut start = Point::ZERO;
        let mut cur = Point::ZERO;

        for &cmd in &self.commands {
            match cmd {
                PathCmd::MoveTo(p) => {
                    let sp = Point::new(p.x * scale, p.y * scale);
                    start = sp;
                    cur = sp;
                }
                PathCmd::LineTo(p) => {
                    let sp = Point::new(p.x * scale, p.y * scale);
                    edges.push((cur, sp));
                    cur = sp;
                }
                PathCmd::QuadTo(ctrl, end) => {
                    let p0 = cur;
                    let p1 = Point::new(ctrl.x * scale, ctrl.y * scale);
                    let p2 = Point::new(end.x * scale, end.y * scale);
                    let steps = 12;
                    let mut prev = p0;
                    for i in 1..=steps {
                        let t = (i as f32) / (steps as f32);
                        let inv = 1.0 - t;
                        let pt = Point::new(
                            inv * inv * p0.x + 2.0 * inv * t * p1.x + t * t * p2.x,
                            inv * inv * p0.y + 2.0 * inv * t * p1.y + t * t * p2.y,
                        );
                        edges.push((prev, pt));
                        prev = pt;
                    }
                    cur = p2;
                }
                PathCmd::CubicTo(c1, c2, end) => {
                    let p0 = cur;
                    let p1 = Point::new(c1.x * scale, c1.y * scale);
                    let p2 = Point::new(c2.x * scale, c2.y * scale);
                    let p3 = Point::new(end.x * scale, end.y * scale);
                    let steps = 16;
                    let mut prev = p0;
                    for i in 1..=steps {
                        let t = (i as f32) / (steps as f32);
                        let inv = 1.0 - t;
                        let pt = Point::new(
                            inv * inv * inv * p0.x
                                + 3.0 * inv * inv * t * p1.x
                                + 3.0 * inv * t * t * p2.x
                                + t * t * t * p3.x,
                            inv * inv * inv * p0.y
                                + 3.0 * inv * inv * t * p1.y
                                + 3.0 * inv * t * t * p2.y
                                + t * t * t * p3.y,
                        );
                        edges.push((prev, pt));
                        prev = pt;
                    }
                    cur = p3;
                }
                PathCmd::Close => {
                    if cur != start {
                        edges.push((cur, start));
                        cur = start;
                    }
                }
            }
        }
        edges
    }

    /// Rasterizes the path with 4x vertical supersampling (non-zero winding rule) into RGBA8 bytes
    /// ready for GPU atlas upload or direct CPU blitting.
    pub fn rasterize_rgba8(&self, width: u32, height: u32, scale: f32, color: Color) -> Vec<u8> {
        let w = width as usize;
        let h = height as usize;
        let mut out = vec![0_u8; w * h * 4];
        let edges = self.flatten(scale);
        if edges.is_empty() || w == 0 || h == 0 {
            return out;
        }

        let rgba = color.to_rgba8();
        let mut crossings: Vec<(f32, i32)> = Vec::with_capacity(32);

        for py in 0..h {
            let mut row_cov = vec![0.0_f32; w];
            for sub in 0..4 {
                let sy = (py as f32) + ((sub as f32) + 0.5) * 0.25;
                crossings.clear();
                for &(a, b) in &edges {
                    let (y0, y1, x0, x1, dir) = if a.y < b.y {
                        (a.y, b.y, a.x, b.x, 1)
                    } else {
                        (b.y, a.y, b.x, a.x, -1)
                    };
                    if sy >= y0 && sy < y1 {
                        let t = (sy - y0) / (y1 - y0);
                        crossings.push((x0 + t * (x1 - x0), dir));
                    }
                }
                crossings.sort_by(|a, b| a.0.total_cmp(&b.0));

                let mut winding = 0_i32;
                let mut span_start = 0.0_f32;
                for &(x, dir) in &crossings {
                    let prev_nonzero = winding != 0;
                    winding += dir;
                    let now_nonzero = winding != 0;
                    if !prev_nonzero && now_nonzero {
                        span_start = x;
                    } else if prev_nonzero && !now_nonzero {
                        let x0 = span_start.max(0.0);
                        let x1 = x.min(w as f32);
                        if x1 > x0 {
                            let first = x0.floor() as usize;
                            let last = (x1.ceil() as usize).min(w);
                            for (px, cov_cell) in
                                row_cov.iter_mut().enumerate().take(last).skip(first)
                            {
                                let left = (px as f32).max(x0);
                                let right = ((px + 1) as f32).min(x1);
                                *cov_cell += (right - left).max(0.0) * 0.25;
                            }
                        }
                    }
                }
            }

            for (px, &cov) in row_cov.iter().enumerate() {
                if cov > 0.001 {
                    let idx = (py * w + px) * 4;
                    let a =
                        ((f32::from(rgba[3]) / 255.0) * cov.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                    out[idx] = rgba[0];
                    out[idx + 1] = rgba[1];
                    out[idx + 2] = rgba[2];
                    out[idx + 3] = a;
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triangle_path_rasterizes_center_and_leaves_corners_transparent() {
        let mut path = VectorPath::new();
        path.move_to(16.0, 2.0)
            .line_to(30.0, 30.0)
            .line_to(2.0, 30.0)
            .close();

        let pixels = path.rasterize_rgba8(32, 32, 1.0, Color::WHITE);
        let center_alpha = pixels[(20 * 32 + 16) * 4 + 3];
        let corner_alpha = pixels[3];
        assert_eq!(center_alpha, 255);
        assert_eq!(corner_alpha, 0);
    }
}
