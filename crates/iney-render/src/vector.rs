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

    /// Appends a fast adaptive regular polygon approximating a round cap/join disc (8–16 edges
    /// instead of 4 cubics = 64 flattened edges).
    fn add_round_disc(&mut self, cx: f32, cy: f32, r: f32) {
        let segs = if r <= 2.0 {
            8_usize
        } else if r <= 6.0 {
            12_usize
        } else {
            16_usize
        };
        let step = std::f32::consts::TAU / (segs as f32);
        self.move_to(cx + r, cy);
        for i in 1..segs {
            let (s, c) = ((i as f32) * step).sin_cos();
            self.line_to(cx + r * c, cy + r * s);
        }
        self.close();
    }

    /// Expands this path's segments into a filled outline polygon with thickness `style.width`.
    #[must_use]
    pub fn stroke_to_path(&self, style: StrokeStyle) -> Self {
        let mut out = Self::new();
        self.stroke_into_path(style, &mut out);
        out
    }

    fn stroke_into_path(&self, style: StrokeStyle, out: &mut Self) {
        let half = (style.width * 0.5).max(0.25);
        let mut edges = Vec::with_capacity(self.commands.len() * 2);
        self.flatten_into(1.0, &mut edges);
        out.commands.clear();
        out.commands.reserve(edges.len() * 8);
        let mut prev_end: Option<Point> = None;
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
                // Skip duplicate cap disc at shared interior polyline vertices!
                let joined_prev = prev_end
                    .is_some_and(|pe| (pe.x - a.x).abs() < 1e-3 && (pe.y - a.y).abs() < 1e-3);
                if !joined_prev {
                    out.add_round_disc(a.x, a.y, half);
                }
                out.add_round_disc(b.x, b.y, half);
            }
            prev_end = Some(b);
        }
    }

    /// Flattens curves into line segments suitable for fast scanline rasterization.
    fn flatten(&self, scale: f32) -> Vec<(Point, Point)> {
        let mut edges = Vec::with_capacity(self.commands.len() * 2);
        self.flatten_into(scale, &mut edges);
        edges
    }

    fn flatten_into(&self, scale: f32, edges: &mut Vec<(Point, Point)>) {
        edges.clear();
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

#[derive(Debug, Clone, Copy)]
struct ActiveEdge {
    y0: f32,
    y1: f32,
    x0: f32,
    dx_dy: f32,
    dir: i8,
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
    raw_edges: Vec<(Point, Point)>,
    active_edges: Vec<ActiveEdge>,
    stroke_scratch: VectorPath,
    line_scratch: VectorPath,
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
            raw_edges: Vec::with_capacity(64),
            active_edges: Vec::with_capacity(64),
            stroke_scratch: VectorPath::new(),
            line_scratch: VectorPath::new(),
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
        if w == 0 || h == 0 {
            return;
        }
        path.flatten_into(scale, &mut self.raw_edges);
        if self.raw_edges.is_empty() {
            return;
        }

        // Precompute non-horizontal sorted edges + tight Y bounds (eliminates per-scanline division
        // and skips empty top/bottom scanlines completely).
        let h_f = h as f32;
        self.active_edges.clear();
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &(a, b) in &self.raw_edges {
            if (a.y - b.y).abs() < 1e-6 {
                continue;
            }
            let (y0, y1, x0, x1, dir) = if a.y < b.y {
                (a.y, b.y, a.x, b.x, 1_i8)
            } else {
                (b.y, a.y, b.x, a.x, -1_i8)
            };
            if y1 <= 0.0 || y0 >= h_f {
                continue;
            }
            min_y = min_y.min(y0);
            max_y = max_y.max(y1);
            self.active_edges.push(ActiveEdge {
                y0,
                y1,
                x0,
                dx_dy: (x1 - x0) / (y1 - y0),
                dir,
            });
        }
        if self.active_edges.is_empty() {
            return;
        }
        self.active_edges.sort_by(|a, b| a.y0.total_cmp(&b.y0));

        let py_start = (min_y.floor().max(0.0) as usize).min(h);
        let py_end = (max_y.ceil().min(h_f) as usize).min(h);
        if py_start >= py_end {
            return;
        }

        let rgba = color.to_rgba8();
        let src_a = f32::from(rgba[3]) / 255.0;
        self.row_cov.resize(w, 0.0);

        let mut active_lo = 0_usize;
        let edge_count = self.active_edges.len();
        let mut active_max_y1 = 0.0_f32;
        let mut active_hi = 0_usize;

        for py in py_start..py_end {
            let row_top = py as f32;
            let row_bot = (py + 1) as f32;
            while active_hi < edge_count && self.active_edges[active_hi].y0 < row_bot {
                active_max_y1 = active_max_y1.max(self.active_edges[active_hi].y1);
                active_hi += 1;
            }
            while active_lo < active_hi && self.active_edges[active_lo].y1 <= row_top {
                active_lo += 1;
            }
            if active_lo >= active_hi || active_max_y1 <= row_top {
                continue;
            }

            let mut dirty_x0 = w;
            let mut dirty_x1 = 0_usize;

            for sub in 0..4 {
                let sy = row_top + ((sub as f32) + 0.5) * 0.25;
                self.crossings.clear();
                for edge in &self.active_edges[active_lo..active_hi] {
                    if sy >= edge.y0 && sy < edge.y1 {
                        self.crossings
                            .push((edge.x0 + (sy - edge.y0) * edge.dx_dy, i32::from(edge.dir)));
                    }
                }
                if self.crossings.len() < 2 {
                    continue;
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
                            dirty_x0 = dirty_x0.min(first);
                            dirty_x1 = dirty_x1.max(last);
                            let full_lo = (x0.ceil() as usize).min(last);
                            let full_hi = (x1.floor() as usize).max(full_lo).min(last);
                            if first < full_lo {
                                let left = (first as f32).max(x0);
                                let right = ((first + 1) as f32).min(x1);
                                self.row_cov[first] += (right - left).max(0.0) * 0.25;
                            }
                            for cov_cell in &mut self.row_cov[full_lo..full_hi] {
                                *cov_cell += 0.25;
                            }
                            if full_hi < last {
                                let left = (full_hi as f32).max(x0);
                                let right = ((full_hi + 1) as f32).min(x1);
                                self.row_cov[full_hi] += (right - left).max(0.0) * 0.25;
                            }
                        }
                    }
                }
            }

            if dirty_x0 < dirty_x1 {
                let row_base = py * w;
                for px in dirty_x0..dirty_x1 {
                    let cov = self.row_cov[px];
                    self.row_cov[px] = 0.0;
                    if cov > 0.001 {
                        let a = (src_a * cov.clamp(0.0, 1.0)).clamp(0.0, 1.0);
                        blend_pixel(&mut self.pixels, (row_base + px) * 4, rgba, a);
                    }
                }
            }
        }
    }

    /// Composites a stroked [`VectorPath`] onto this buffer (reusing internal path scratch).
    pub fn stroke_path(&mut self, path: &VectorPath, scale: f32, color: Color, style: StrokeStyle) {
        let mut scratch = std::mem::take(&mut self.stroke_scratch);
        path.stroke_into_path(style, &mut scratch);
        self.fill_path(&scratch, scale, color);
        self.stroke_scratch = scratch;
    }

    /// Composites an anti-aliased line segment from `a` to `b` (zero heap allocation after warmup).
    pub fn draw_line(&mut self, a: Point, b: Point, width: f32, scale: f32, color: Color) {
        let mut p = std::mem::take(&mut self.line_scratch);
        p.commands.clear();
        p.move_to(a.x, a.y).line_to(b.x, b.y);
        self.stroke_path(&p, scale, color, StrokeStyle::new(width));
        self.line_scratch = p;
    }

    /// Composites a solid axis-aligned rectangle directly onto pixel bounds (zero `VectorPath` overhead).
    pub fn fill_rect(&mut self, rect: Rect, scale: f32, color: Color) {
        let w = self.width as usize;
        let h = self.height as usize;
        if w == 0 || h == 0 || rect.is_empty() {
            return;
        }
        let x0 = (rect.left() * scale).max(0.0);
        let y0 = (rect.top() * scale).max(0.0);
        let x1 = (rect.right() * scale).min(w as f32);
        let y1 = (rect.bottom() * scale).min(h as f32);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let rgba = color.to_rgba8();
        let src_a = f32::from(rgba[3]) / 255.0;
        let px0 = x0.floor() as usize;
        let py0 = y0.floor() as usize;
        let px1 = (x1.ceil() as usize).min(w);
        let py1 = (y1.ceil() as usize).min(h);
        for py in py0..py1 {
            let cy = (((py + 1) as f32).min(y1) - (py as f32).max(y0)).max(0.0);
            if cy <= 0.001 {
                continue;
            }
            let row_base = py * w;
            for px in px0..px1 {
                let cx = (((px + 1) as f32).min(x1) - (px as f32).max(x0)).max(0.0);
                let cov = cx * cy;
                if cov > 0.001 {
                    let a = (src_a * cov).clamp(0.0, 1.0);
                    blend_pixel(&mut self.pixels, (row_base + px) * 4, rgba, a);
                }
            }
        }
    }
}

#[inline]
fn blend_pixel(dst: &mut [u8], idx: usize, src: [u8; 4], src_alpha: f32) {
    if src_alpha <= 1e-5 {
        return;
    }
    let dst_a_u8 = dst[idx + 3];
    if dst_a_u8 == 0 {
        dst[idx] = src[0];
        dst[idx + 1] = src[1];
        dst[idx + 2] = src[2];
        dst[idx + 3] = (src_alpha * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        return;
    }
    if src_alpha >= 0.998 {
        dst[idx] = src[0];
        dst[idx + 1] = src[1];
        dst[idx + 2] = src[2];
        dst[idx + 3] = 255;
        return;
    }
    if dst_a_u8 == 255 {
        let inv = 1.0 - src_alpha;
        for c in 0..3 {
            let out_c = f32::from(src[c]) * src_alpha + f32::from(dst[idx + c]) * inv;
            dst[idx + c] = (out_c + 0.5).clamp(0.0, 255.0) as u8;
        }
        return;
    }
    let dst_a = f32::from(dst_a_u8) / 255.0;
    let inv = 1.0 - src_alpha;
    let dst_contrib = dst_a * inv;
    let out_a = src_alpha + dst_contrib;
    if out_a <= 1e-5 {
        return;
    }
    let inv_out_a = 1.0 / out_a;
    for c in 0..3 {
        let s = f32::from(src[c]);
        let d = f32::from(dst[idx + c]);
        let out_c = (s * src_alpha + d * dst_contrib) * inv_out_a;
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
