//! Compact zero-dependency 2D vector path builder, Bezier stroker, anti-aliased scanline
//! rasterizer, and reusable RGBA8 [`CanvasBuffer`] for icons, charts, diagrams, and GPU canvases.

use iney_math::{Color, Point, Rect};

/// Stroke end-cap style for open subpaths.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LineCap {
    #[default]
    Butt,
    Round,
    Square,
}

/// Stroke styling parameters for [`VectorPath::stroke_rgba8`] and [`CanvasBuffer::stroke_path`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StrokeStyle {
    pub width: f32,
    pub cap: LineCap,
}

impl Default for StrokeStyle {
    fn default() -> Self {
        Self {
            width: 2.0,
            cap: LineCap::Round,
        }
    }
}

impl StrokeStyle {
    #[must_use]
    pub const fn new(width: f32) -> Self {
        Self {
            width,
            cap: LineCap::Round,
        }
    }

    #[must_use]
    pub const fn with_cap(mut self, cap: LineCap) -> Self {
        self.cap = cap;
        self
    }
}

/// Vector path command.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo(Point),
    LineTo(Point),
    QuadTo(Point, Point),
    CubicTo(Point, Point, Point),
    Close,
}

/// Reusable 2D vector path supporting lines, quadratic/cubic Bezier curves, arcs, rounded rects,
/// circles, polylines, non-zero fills, and anti-aliased stroking.
#[derive(Debug, Clone, Default)]
pub struct VectorPath {
    pub commands: Vec<PathCmd>,
}

impl VectorPath {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.commands.clear();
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

    /// Appends an axis-aligned rectangle subpath.
    pub fn add_rect(&mut self, rect: Rect) -> &mut Self {
        self.move_to(rect.left(), rect.top())
            .line_to(rect.right(), rect.top())
            .line_to(rect.right(), rect.bottom())
            .line_to(rect.left(), rect.bottom())
            .close()
    }

    /// Appends a rounded rectangle subpath using cubic Bezier corner arcs.
    pub fn add_rounded_rect(&mut self, rect: Rect, radius: f32) -> &mut Self {
        let rad = radius
            .max(0.0)
            .min(rect.width() * 0.5)
            .min(rect.height() * 0.5);
        if rad <= 0.01 {
            return self.add_rect(rect);
        }
        // Standard kappa = 4*(sqrt(2)-1)/3 for circular cubic Bezier approximation.
        let kappa = rad * 0.552_284_8;
        let left = rect.left();
        let top = rect.top();
        let right = rect.right();
        let bottom = rect.bottom();
        self.move_to(left + rad, top)
            .line_to(right - rad, top)
            .cubic_to(
                right - rad + kappa,
                top,
                right,
                top + rad - kappa,
                right,
                top + rad,
            )
            .line_to(right, bottom - rad)
            .cubic_to(
                right,
                bottom - rad + kappa,
                right - rad + kappa,
                bottom,
                right - rad,
                bottom,
            )
            .line_to(left + rad, bottom)
            .cubic_to(
                left + rad - kappa,
                bottom,
                left,
                bottom - rad + kappa,
                left,
                bottom - rad,
            )
            .line_to(left, top + rad)
            .cubic_to(
                left,
                top + rad - kappa,
                left + rad - kappa,
                top,
                left + rad,
                top,
            )
            .close()
    }

    /// Appends a closed circle subpath centered at `(cx, cy)` with `radius`.
    pub fn add_circle(&mut self, cx: f32, cy: f32, radius: f32) -> &mut Self {
        let r = radius.max(0.0);
        if r <= 0.01 {
            return self;
        }
        let k = r * 0.552_284_8;
        self.move_to(cx + r, cy)
            .cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r)
            .cubic_to(cx - k, cy + r, cx - r, cy + k, cx - r, cy)
            .cubic_to(cx - r, cy - k, cx - k, cy - r, cx, cy - r)
            .cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy)
            .close()
    }

    /// Appends an open circular arc from `start_angle` to `end_angle` (radians).
    pub fn add_arc(
        &mut self,
        cx: f32,
        cy: f32,
        radius: f32,
        start_angle: f32,
        end_angle: f32,
    ) -> &mut Self {
        let rad = radius.max(0.0);
        let sweep = end_angle - start_angle;
        if rad <= 0.01 || sweep.abs() < 1e-5 {
            return self;
        }
        let segments = ((sweep.abs() / (std::f32::consts::FRAC_PI_4 * 0.5)).ceil() as usize).max(4);
        for i in 0..=segments {
            let frac = (i as f32) / (segments as f32);
            let angle = start_angle + sweep * frac;
            let px = cx + rad * angle.cos();
            let py = cy + rad * angle.sin();
            if i == 0 {
                self.move_to(px, py);
            } else {
                self.line_to(px, py);
            }
        }
        self
    }

    /// Appends an open polyline connecting `points` (ideal for charts, sparklines, and waveforms).
    pub fn add_polyline(&mut self, points: &[Point]) -> &mut Self {
        if let Some((&first, rest)) = points.split_first() {
            self.move_to(first.x, first.y);
            for &pt in rest {
                self.line_to(pt.x, pt.y);
            }
        }
        self
    }

    /// Computes a tight bounding box over all flattened path points.
    #[must_use]
    pub fn bounds(&self) -> Option<Rect> {
        let edges = self.flatten(1.0);
        let first = edges.first()?.0;
        let mut min_x = first.x;
        let mut min_y = first.y;
        let mut max_x = first.x;
        let mut max_y = first.y;
        for &(a, b) in &edges {
            min_x = min_x.min(a.x).min(b.x);
            min_y = min_y.min(a.y).min(b.y);
            max_x = max_x.max(a.x).max(b.x);
            max_y = max_y.max(a.y).max(b.y);
        }
        Some(Rect::new(min_x, min_y, max_x - min_x, max_y - min_y))
    }

    /// Expands this path's segments into a filled outline polygon with thickness `style.width`.
    #[must_use]
    pub fn stroke_to_path(&self, style: StrokeStyle) -> Self {
        let half = (style.width * 0.5).max(0.25);
        let edges = self.flatten(1.0);
        let mut out = Self::new();
        for &(a, b) in &edges {
            let dx = b.x - a.x;
            let dy = b.y - a.y;
            let len = dx.hypot(dy);
            if len < 1e-4 {
                continue;
            }
            let ux = dx / len;
            let uy = dy / len;
            let nx = -uy * half;
            let ny = ux * half;
            let (p0, p1) = match style.cap {
                LineCap::Square => (
                    Point::new(a.x - ux * half, a.y - uy * half),
                    Point::new(b.x + ux * half, b.y + uy * half),
                ),
                LineCap::Butt | LineCap::Round => (a, b),
            };
            out.move_to(p0.x + nx, p0.y + ny)
                .line_to(p1.x + nx, p1.y + ny)
                .line_to(p1.x - nx, p1.y - ny)
                .line_to(p0.x - nx, p0.y - ny)
                .close();
            if style.cap == LineCap::Round {
                out.add_circle(a.x, a.y, half);
                out.add_circle(b.x, b.y, half);
            }
        }
        out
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

    /// Rasterizes the filled path with 4x vertical supersampling (non-zero winding rule) into RGBA8
    /// bytes ready for GPU atlas upload or direct CPU blitting.
    pub fn rasterize_rgba8(&self, width: u32, height: u32, scale: f32, color: Color) -> Vec<u8> {
        let mut buf = CanvasBuffer::new(width, height);
        buf.fill_path(self, scale, color);
        buf.into_pixels()
    }

    /// Rasterizes the stroked path with anti-aliased 4x supersampling into RGBA8 bytes.
    pub fn stroke_rgba8(
        &self,
        width: u32,
        height: u32,
        scale: f32,
        color: Color,
        style: StrokeStyle,
    ) -> Vec<u8> {
        let outline = self.stroke_to_path(style);
        outline.rasterize_rgba8(width, height, scale, color)
    }
}

/// Reusable RGBA8 offscreen drawing surface supporting Porter-Duff `SrcOver` compositing of
/// vector fills, strokes, rectangles, and lines (zero re-allocation across redraws of equal size).
#[derive(Debug, Clone)]
pub struct CanvasBuffer {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    row_cov: Vec<f32>,
    crossings: Vec<(f32, i32)>,
}

impl CanvasBuffer {
    #[must_use]
    pub fn new(width: u32, height: u32) -> Self {
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        Self {
            width,
            height,
            pixels: vec![0_u8; len],
            row_cov: Vec::with_capacity(width as usize),
            crossings: Vec::with_capacity(32),
        }
    }

    /// Resizes the buffer (reusing heap capacity when possible) and clears to transparent.
    pub fn resize(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        let len = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        self.pixels.resize(len, 0);
        self.pixels.fill(0);
    }

    pub fn clear(&mut self, color: Color) {
        let rgba = color.to_rgba8();
        if rgba == [0, 0, 0, 0] {
            self.pixels.fill(0);
            return;
        }
        for px in self.pixels.as_chunks_mut::<4>().0 {
            *px = rgba;
        }
    }

    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    #[must_use]
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    #[must_use]
    pub fn into_pixels(self) -> Vec<u8> {
        self.pixels
    }

    /// Composites a filled [`VectorPath`] onto this buffer using 4x vertical supersampling and
    /// Porter-Duff `SrcOver` alpha blending.
    pub fn fill_path(&mut self, path: &VectorPath, scale: f32, color: Color) {
        let w = self.width as usize;
        let h = self.height as usize;
        let edges = path.flatten(scale);
        if edges.is_empty() || w == 0 || h == 0 {
            return;
        }

        let rgba = color.to_rgba8();
        let src_a = f32::from(rgba[3]) / 255.0;
        self.row_cov.resize(w, 0.0);

        for py in 0..h {
            self.row_cov.fill(0.0);
            for sub in 0..4 {
                let sy = (py as f32) + ((sub as f32) + 0.5) * 0.25;
                self.crossings.clear();
                for &(a, b) in &edges {
                    let (y0, y1, x0, x1, dir) = if a.y < b.y {
                        (a.y, b.y, a.x, b.x, 1)
                    } else {
                        (b.y, a.y, b.x, a.x, -1)
                    };
                    if sy >= y0 && sy < y1 {
                        let t = (sy - y0) / (y1 - y0);
                        self.crossings.push((x0 + t * (x1 - x0), dir));
                    }
                }
                self.crossings.sort_by(|a, b| a.0.total_cmp(&b.0));

                let mut winding = 0_i32;
                let mut span_start = 0.0_f32;
                for &(x, dir) in &self.crossings {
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
                                self.row_cov.iter_mut().enumerate().take(last).skip(first)
                            {
                                let left = (px as f32).max(x0);
                                let right = ((px + 1) as f32).min(x1);
                                *cov_cell += (right - left).max(0.0) * 0.25;
                            }
                        }
                    }
                }
            }

            for (px, &cov) in self.row_cov.iter().enumerate() {
                if cov > 0.001 {
                    let a = (src_a * cov.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                    blend_pixel(&mut self.pixels, (py * w + px) * 4, rgba, a);
                }
            }
        }
    }

    /// Composites a stroked [`VectorPath`] onto this buffer.
    pub fn stroke_path(&mut self, path: &VectorPath, scale: f32, color: Color, style: StrokeStyle) {
        let outline = path.stroke_to_path(style);
        self.fill_path(&outline, scale, color);
    }

    /// Composites an anti-aliased line segment from `a` to `b`.
    pub fn draw_line(&mut self, a: Point, b: Point, width: f32, scale: f32, color: Color) {
        let mut p = VectorPath::new();
        p.move_to(a.x, a.y).line_to(b.x, b.y);
        self.stroke_path(&p, scale, color, StrokeStyle::new(width));
    }

    /// Composites a solid axis-aligned rectangle onto this buffer.
    pub fn fill_rect(&mut self, rect: Rect, scale: f32, color: Color) {
        let mut p = VectorPath::new();
        p.add_rect(rect);
        self.fill_path(&p, scale, color);
    }
}

#[inline]
fn blend_pixel(dst: &mut [u8], idx: usize, src: [u8; 4], src_alpha: f32) {
    let dst_a = f32::from(dst[idx + 3]) / 255.0;
    let out_a = src_alpha + dst_a * (1.0 - src_alpha);
    if out_a <= 1e-5 {
        return;
    }
    let inv = 1.0 - src_alpha;
    for c in 0..3 {
        let s = f32::from(src[c]);
        let d = f32::from(dst[idx + c]);
        let out_c = (s * src_alpha + d * dst_a * inv) / out_a;
        dst[idx + c] = (out_c + 0.5).clamp(0.0, 255.0) as u8;
    }
    dst[idx + 3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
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

    #[test]
    fn vector_shapes_stroking_bounds_and_canvas_buffer_src_over_blend() {
        let mut circle = VectorPath::new();
        circle.add_circle(32.0, 32.0, 20.0);
        let b = circle.bounds().expect("circle bounds");
        assert!((b.width() - 40.0).abs() < 1.0);
        assert!((b.height() - 40.0).abs() < 1.0);

        let mut buf = CanvasBuffer::new(64, 64);
        buf.fill_path(&circle, 1.0, Color::from_srgb(0.9, 0.1, 0.1, 1.0));
        // Stroke a horizontal line across the circle center in bright green.
        let mut line = VectorPath::new();
        line.add_polyline(&[Point::new(4.0, 32.0), Point::new(60.0, 32.0)]);
        buf.stroke_path(
            &line,
            1.0,
            Color::from_srgb(0.1, 0.9, 0.1, 1.0),
            StrokeStyle::new(6.0).with_cap(LineCap::Round),
        );

        let px = buf.pixels();
        let center = (32 * 64 + 32) * 4;
        let above = (20 * 64 + 32) * 4;
        // Center is green stroke over red circle; (32, 20) is pure red circle interior.
        assert!(px[center + 1] > 200 && px[center] < 60);
        assert!(px[above] > 200 && px[above + 1] < 60);
    }
}
