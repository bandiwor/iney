//! Dynamic shelf-packed texture atlas (R8 glyphs, RGBA8 images/emoji/vectors) with dirty tracking.

use std::num::NonZeroU32;

use iney_math::Rect;

use crate::PixelFormat;

type DirtyRect = (u32, u32, NonZeroU32, NonZeroU32);

const _: () = {
    assert!(size_of::<Option<DirtyRect>>() == 16);
};

#[derive(Debug, Clone, Copy)]
struct Shelf {
    y: u32,
    height: u32,
    next_x: u32,
}

/// Allocated rectangle inside an atlas page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtlasAlloc {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    /// Normalized `[0, 1]` UV rectangle.
    pub uv: Rect,
}

/// CPU-mirrored shelf-packed texture atlas with incremental dirty-rect tracking for GPU uploads.
#[derive(Debug, Clone)]
pub struct ShelfAtlas {
    width: u32,
    height: u32,
    format: PixelFormat,
    pixels: Vec<u8>,
    shelves: Vec<Shelf>,
    dirty: bool,
    full_dirty: bool,
    dirty_rect: Option<DirtyRect>,
    generation: u64,
}

impl ShelfAtlas {
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Self {
        let bpp = match format {
            PixelFormat::R8 | PixelFormat::Nv12 => 1,
            PixelFormat::Rgba8 => 4,
        };
        let dirty_rect = NonZeroU32::new(width)
            .zip(NonZeroU32::new(height))
            .map(|(w, h)| (0, 0, w, h));
        Self {
            width,
            height,
            format,
            pixels: vec![0_u8; (width as usize) * (height as usize) * bpp],
            shelves: Vec::new(),
            dirty: true,
            full_dirty: true,
            dirty_rect,
            generation: 1,
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn format(&self) -> PixelFormat {
        self.format
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn take_dirty(&mut self) -> bool {
        let was_dirty = std::mem::replace(&mut self.dirty, false);
        self.full_dirty = false;
        self.dirty_rect = None;
        was_dirty
    }

    /// Peeks the bounding dirty rectangle `(x, y, width, height)` without clearing dirty state.
    pub fn dirty_rect(&self) -> Option<(u32, u32, u32, u32)> {
        if !self.dirty {
            return None;
        }
        if self.full_dirty {
            Some((0, 0, self.width, self.height))
        } else {
            self.dirty_rect.map(|(x, y, w, h)| (x, y, w.get(), h.get()))
        }
    }

    /// Returns the bounding dirty rectangle `(x, y, width, height)` modified since the last upload,
    /// or `None` if the atlas is clean. Clears dirty tracking.
    pub fn take_dirty_rect(&mut self) -> Option<(u32, u32, u32, u32)> {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let full = std::mem::replace(&mut self.full_dirty, false);
        let rect = self.dirty_rect.take();
        if full {
            Some((0, 0, self.width, self.height))
        } else {
            rect.map(|(x, y, w, h)| (x, y, w.get(), h.get()))
        }
    }

    fn mark_dirty_rect(&mut self, x: u32, y: u32, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        self.dirty = true;
        if self.full_dirty {
            return;
        }
        let x0 = x.min(self.width);
        let y0 = y.min(self.height);
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        self.dirty_rect = match self.dirty_rect {
            Some((ox, oy, ow, oh)) => {
                let nx0 = ox.min(x0);
                let ny0 = oy.min(y0);
                let nx1 = ox.saturating_add(ow.get()).max(x1);
                let ny1 = oy.saturating_add(oh.get()).max(y1);
                NonZeroU32::new(nx1 - nx0)
                    .zip(NonZeroU32::new(ny1 - ny0))
                    .map(|(nw, nh)| (nx0, ny0, nw, nh))
            }
            None => NonZeroU32::new(x1 - x0)
                .zip(NonZeroU32::new(y1 - y0))
                .map(|(nw, nh)| (x0, y0, nw, nh)),
        };
    }

    /// Clears the atlas and bumps its generation counter (used when glyph cache fills up).
    pub fn clear(&mut self) {
        self.pixels.fill(0);
        self.shelves.clear();
        self.dirty = true;
        self.full_dirty = true;
        self.dirty_rect = NonZeroU32::new(self.width)
            .zip(NonZeroU32::new(self.height))
            .map(|(w, h)| (0, 0, w, h));
        self.generation += 1;
    }

    /// Packs a bitmap of size `(w, h)` with 1px gutter padding to avoid bilinear bleed.
    pub fn allocate(&mut self, w: u32, h: u32, data: &[u8]) -> Option<AtlasAlloc> {
        if w == 0 || h == 0 || w + 2 > self.width || h + 2 > self.height {
            return None;
        }
        let pw = w + 1;
        let ph = h + 1;

        // Try best-fit existing shelf.
        let mut chosen = None;
        for (idx, shelf) in self.shelves.iter().enumerate() {
            if shelf.height >= ph && shelf.height <= ph + 16 && shelf.next_x + pw <= self.width {
                chosen = Some(idx);
                break;
            }
        }

        let (x, y) = if let Some(idx) = chosen {
            let row = &mut self.shelves[idx];
            let x = row.next_x;
            row.next_x += pw;
            (x, row.y)
        } else {
            let next_y = self.shelves.last().map_or(1, |last| last.y + last.height);
            if next_y + ph > self.height {
                return None;
            }
            self.shelves.push(Shelf {
                y: next_y,
                height: ph,
                next_x: 1 + pw,
            });
            (1, next_y)
        };

        self.blit(x, y, w, h, data);
        self.mark_dirty_rect(x, y, w, h);

        let inv_w = 1.0 / (self.width as f32);
        let inv_h = 1.0 / (self.height as f32);
        Some(AtlasAlloc {
            x,
            y,
            width: w,
            height: h,
            uv: Rect::new(
                (x as f32) * inv_w,
                (y as f32) * inv_h,
                (w as f32) * inv_w,
                (h as f32) * inv_h,
            ),
        })
    }

    /// Overwrites an existing allocation in place (zero atlas churn for live video / dynamic canvases).
    pub fn update_region(&mut self, alloc: AtlasAlloc, data: &[u8]) {
        if alloc.x + alloc.width <= self.width && alloc.y + alloc.height <= self.height {
            self.blit(alloc.x, alloc.y, alloc.width, alloc.height, data);
            self.mark_dirty_rect(alloc.x, alloc.y, alloc.width, alloc.height);
        }
    }

    fn blit(&mut self, dst_x: u32, dst_y: u32, w: u32, h: u32, src: &[u8]) {
        let bpp = match self.format {
            PixelFormat::R8 | PixelFormat::Nv12 => 1,
            PixelFormat::Rgba8 => 4,
        };
        let row_bytes = (w as usize) * bpp;
        let atlas_stride = (self.width as usize) * bpp;
        for row in 0..(h as usize) {
            let src_off = row * row_bytes;
            let dst_off = ((dst_y as usize) + row) * atlas_stride + (dst_x as usize) * bpp;
            if src_off + row_bytes <= src.len() && dst_off + row_bytes <= self.pixels.len() {
                self.pixels[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&src[src_off..src_off + row_bytes]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shelf_atlas_packs_multiple_rects_without_overlap() {
        let mut atlas = ShelfAtlas::new(128, 128, PixelFormat::R8);
        let a = atlas.allocate(16, 16, &[255; 256]).expect("alloc a");
        let b = atlas.allocate(20, 14, &[128; 280]).expect("alloc b");
        assert!(a.x + a.width < b.x || a.y + a.height < b.y);
        assert!(atlas.take_dirty());
        assert!(!atlas.take_dirty());
    }
}
