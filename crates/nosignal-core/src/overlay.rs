//! Drawing on the 4:3 raster with real typefaces: text, fills and gradients
//! composited over a picture before it is encoded into the signal.
//!
//! The raster is `PIC_LEN` samples by `RASTER_H` lines.  A sample is much
//! narrower than a line is tall, so glyphs are rasterised at `GLYPH_PX_PER_LINE` times the
//! line resolution and box-filtered into the raster with that anisotropy.

use std::collections::HashMap;
use std::ops::Range;

use crate::analogtv::consts::{PIC_LEN, VISLINES};
use fontdue::{Font, FontSettings, Metrics};

/// Raster width in samples.
pub const RASTER_W: usize = PIC_LEN;
/// Raster height in lines (the visible lines plus overscan top and bottom).
pub const RASTER_H: usize = VISLINES + 10;
/// Height of one sample as a fraction of a line, on a 4:3 screen.
pub const SAMPLE_ASPECT: f32 = (4.0 / 3.0) / (RASTER_W as f32 / RASTER_H as f32);
/// Glyph pixels per raster line (vertical supersampling).
const GLYPH_PX_PER_LINE: f32 = 4.0;

/// An RGB surface to draw on: the TV raster (tall, narrow samples) or an
/// ordinary square-pixel image such as a dialog.
#[derive(Debug)]
pub struct Canvas<'a> {
    /// Tightly packed `width * height * 3` bytes.
    pub rgb: &'a mut [u8],
    /// Width in samples or pixels.
    pub width: usize,
    /// Height in lines or pixels.
    pub height: usize,
    /// Height of one column as a fraction of a row (1.0 for square pixels).
    pub sample_aspect: f32,
}

impl<'a> Canvas<'a> {
    /// The TV raster.
    pub fn raster(rgb: &'a mut [u8]) -> Self {
        Self {
            rgb,
            width: RASTER_W,
            height: RASTER_H,
            sample_aspect: SAMPLE_ASPECT,
        }
    }

    /// A square-pixel image.
    pub fn square(rgb: &'a mut [u8], width: usize, height: usize) -> Self {
        Self {
            rgb,
            width,
            height,
            sample_aspect: 1.0,
        }
    }

    /// Glyph pixels per column on this canvas.
    fn glyph_px_per_column(&self) -> f32 {
        GLYPH_PX_PER_LINE * self.sample_aspect
    }

    #[inline]
    fn blend(&mut self, x: usize, y: usize, color: [u8; 3], a: f32) {
        let i = (y * self.width + x) * 3;
        for (dst, &c) in self.rgb[i..i + 3].iter_mut().zip(&color) {
            let d = f32::from(*dst);
            *dst = (d + (f32::from(c) - d) * a).round().clamp(0.0, 255.0) as u8;
        }
    }
}

static BEBAS: &[u8] = include_bytes!("../../../assets/fonts/BebasNeue-Regular.ttf");

/// Which typeface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Face {
    /// Bebas Neue: a condensed, all-caps sans for captions and tickers.
    Condensed,
}

/// The typefaces plus a glyph cache.
pub struct Typesetter {
    condensed: Font,
    cache: HashMap<(Face, char, u32), (Metrics, Vec<u8>)>,
}

impl std::fmt::Debug for Typesetter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Typesetter")
            .field("cached_glyphs", &self.cache.len())
            .finish()
    }
}

impl Default for Typesetter {
    fn default() -> Self {
        Self::new()
    }
}

impl Typesetter {
    /// Load the embedded typefaces.
    pub fn new() -> Self {
        let settings = FontSettings::default();
        Self {
            condensed: Font::from_bytes(BEBAS, settings).expect("Bebas Neue is a valid font"),
            cache: HashMap::new(),
        }
    }

    fn font(&self, face: Face) -> &Font {
        match face {
            Face::Condensed => &self.condensed,
        }
    }

    fn glyph(&mut self, face: Face, c: char, px: f32) -> &(Metrics, Vec<u8>) {
        let key = (face, c, (px * 4.0) as u32);
        if !self.cache.contains_key(&key) {
            let g = self.font(face).rasterize(c, px);
            self.cache.insert(key, g);
        }
        &self.cache[&key]
    }

    /// Width of `text` in raster samples at `size` lines.
    pub fn width(&mut self, face: Face, size: f32, text: &str) -> f32 {
        self.width_for(SAMPLE_ASPECT, face, size, text)
    }

    /// Width of `text` in columns of a canvas with `sample_aspect`, at
    /// `size` rows.
    pub fn width_for(&mut self, sample_aspect: f32, face: Face, size: f32, text: &str) -> f32 {
        let px = size * GLYPH_PX_PER_LINE;
        let mut w = 0.0;
        for c in text.chars() {
            w += self.glyph(face, c, px).0.advance_width;
        }
        w / (GLYPH_PX_PER_LINE * sample_aspect)
    }

    /// Draw `text` on the raster with its baseline at line `baseline`,
    /// starting at sample `x`, keeping every sample inside `clip`.  `alpha`
    /// blends over the picture.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        rgb: &mut [u8],
        face: Face,
        size: f32,
        text: &str,
        x: f32,
        baseline: f32,
        color: [u8; 3],
        alpha: f32,
        clip: Range<f32>,
    ) {
        self.draw_on(
            &mut Canvas::raster(rgb),
            face,
            size,
            text,
            x,
            baseline,
            color,
            alpha,
            clip,
        );
    }

    /// Draw `text` on any canvas; `size` is in rows, `x`/`baseline`/`clip`
    /// in that canvas's columns and rows.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_on(
        &mut self,
        canvas: &mut Canvas<'_>,
        face: Face,
        size: f32,
        text: &str,
        x: f32,
        baseline: f32,
        color: [u8; 3],
        alpha: f32,
        clip: Range<f32>,
    ) {
        let px = size * GLYPH_PX_PER_LINE;
        let kx = canvas.glyph_px_per_column();
        // Pen position in glyph pixels; the canvas origin maps to (0, 0).
        let mut pen = x * kx;
        let base_px = baseline * GLYPH_PX_PER_LINE;
        for c in text.chars() {
            let (metrics, bitmap) = self.glyph(face, c, px);
            if metrics.width > 0 && metrics.height > 0 {
                let gx0 = pen + metrics.xmin as f32;
                let gy0 = base_px - (metrics.height as i32 + metrics.ymin) as f32;
                blit_glyph(
                    canvas,
                    bitmap,
                    metrics.width,
                    metrics.height,
                    gx0,
                    gy0,
                    color,
                    alpha,
                    &clip,
                );
            }
            pen += metrics.advance_width;
        }
    }
}

/// Composite one glyph bitmap (in glyph pixels at `gx0, gy0`) onto the
/// canvas, averaging the coverage of all glyph pixels under each column.
#[allow(clippy::too_many_arguments)]
fn blit_glyph(
    canvas: &mut Canvas<'_>,
    bitmap: &[u8],
    gw: usize,
    gh: usize,
    gx0: f32,
    gy0: f32,
    color: [u8; 3],
    alpha: f32,
    clip: &Range<f32>,
) {
    let kx = canvas.glyph_px_per_column();
    let ky = GLYPH_PX_PER_LINE;
    let rx0 = ((gx0 / kx).floor().max(clip.start.floor()).max(0.0)) as usize;
    let rx1 = (((gx0 + gw as f32) / kx)
        .ceil()
        .min(clip.end.ceil())
        .min(canvas.width as f32)) as usize;
    let ry0 = ((gy0 / ky).floor().max(0.0)) as usize;
    let ry1 = (((gy0 + gh as f32) / ky).ceil().min(canvas.height as f32)) as usize;
    for ry in ry0..ry1 {
        let py0 = ((ry as f32 * ky - gy0).floor().max(0.0)) as usize;
        let py1 = (((ry + 1) as f32 * ky - gy0).ceil().min(gh as f32)) as usize;
        if py0 >= py1 {
            continue;
        }
        for rx in rx0..rx1 {
            let px0 = ((rx as f32 * kx - gx0).floor().max(0.0)) as usize;
            let px1 = (((rx + 1) as f32 * kx - gx0).ceil().min(gw as f32)) as usize;
            if px0 >= px1 {
                continue;
            }
            let mut sum = 0u32;
            for py in py0..py1 {
                for px in px0..px1 {
                    sum += u32::from(bitmap[py * gw + px]);
                }
            }
            let n = ((py1 - py0) * (px1 - px0)) as f32;
            let cov = sum as f32 / (255.0 * n) * alpha;
            if cov <= 0.002 {
                continue;
            }
            canvas.blend(rx, ry, color, cov);
        }
    }
}

/// Fill a rectangle (samples `x0..x1`, lines `y0..y1`) of the raster.
pub fn fill_rect(
    rgb: &mut [u8],
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    color: [u8; 3],
    alpha: f32,
) {
    fill_rect_on(&mut Canvas::raster(rgb), x0, x1, y0, y1, color, alpha);
}

/// Fill a rectangle (columns `x0..x1`, rows `y0..y1`) with `alpha`.
pub fn fill_rect_on(
    canvas: &mut Canvas<'_>,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    color: [u8; 3],
    alpha: f32,
) {
    for y in y0.min(canvas.height)..y1.min(canvas.height) {
        for x in x0.min(canvas.width)..x1.min(canvas.width) {
            canvas.blend(x, y, color, alpha);
        }
    }
}

/// Fill a rectangle of the raster with a left-to-right gradient.
#[allow(clippy::too_many_arguments)]
pub fn gradient_rect(
    rgb: &mut [u8],
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    left: [u8; 3],
    right: [u8; 3],
    alpha: f32,
) {
    gradient_rect_on(&mut Canvas::raster(rgb), x0, x1, y0, y1, left, right, alpha);
}

/// Fill a rectangle with a left-to-right gradient.
#[allow(clippy::too_many_arguments)]
pub fn gradient_rect_on(
    canvas: &mut Canvas<'_>,
    x0: usize,
    x1: usize,
    y0: usize,
    y1: usize,
    left: [u8; 3],
    right: [u8; 3],
    alpha: f32,
) {
    let span = (x1 as f32 - x0 as f32).max(1.0);
    for y in y0.min(canvas.height)..y1.min(canvas.height) {
        for x in x0.min(canvas.width)..x1.min(canvas.width) {
            let t = (x as f32 - x0 as f32) / span;
            let c = std::array::from_fn(|k| {
                (f32::from(left[k]) + (f32::from(right[k]) - f32::from(left[k])) * t) as u8
            });
            canvas.blend(x, y, c, alpha);
        }
    }
}

/// A filled dot on the raster centred at sample `cx`, line `cy`, radius `r`
/// in lines.
pub fn fill_dot(rgb: &mut [u8], cx: f32, cy: f32, r: f32, color: [u8; 3]) {
    fill_dot_on(&mut Canvas::raster(rgb), cx, cy, r, color);
}

/// A filled, softly edged dot centred at column `cx`, row `cy`, radius `r`
/// in rows.
pub fn fill_dot_on(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, color: [u8; 3]) {
    ring_on(canvas, cx, cy, r, 0.0, color, 1.0);
}

/// A ring (or a dot when `inner` is 0) centred at column `cx`, row `cy`,
/// outer radius `r` and inner radius `inner`, in rows.
#[allow(clippy::too_many_arguments)]
pub fn ring_on(
    canvas: &mut Canvas<'_>,
    cx: f32,
    cy: f32,
    r: f32,
    inner: f32,
    color: [u8; 3],
    alpha: f32,
) {
    let rx = r / canvas.sample_aspect;
    let (x0, x1) = (
        ((cx - rx).floor().max(0.0)) as usize,
        ((cx + rx).ceil().min(canvas.width as f32)) as usize,
    );
    let (y0, y1) = (
        ((cy - r).floor().max(0.0)) as usize,
        ((cy + r).ceil().min(canvas.height as f32)) as usize,
    );
    for y in y0..y1 {
        for x in x0..x1 {
            let dx = (x as f32 + 0.5 - cx) / rx;
            let dy = (y as f32 + 0.5 - cy) / r;
            let d = (dx * dx + dy * dy).sqrt() * r;
            let outer = (r + 0.5 - d).clamp(0.0, 1.0);
            let hole = if inner > 0.0 {
                (d - inner + 0.5).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let a = outer * hole * alpha;
            if a > 0.0 {
                canvas.blend(x, y, color, a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fonts_load_and_text_has_width() {
        let mut t = Typesetter::new();
        let w = t.width(Face::Condensed, 12.0, "LIVE");
        assert!(w > 10.0 && w < 120.0, "{w}");
        let w2 = t.width(Face::Condensed, 24.0, "USE LINUX");
        assert!(w2 > w, "{w2}");
    }

    #[test]
    fn drawn_text_lands_inside_clip() {
        let mut t = Typesetter::new();
        let mut rgb = vec![0u8; RASTER_W * RASTER_H * 3];
        t.draw(
            &mut rgb,
            Face::Condensed,
            12.0,
            "NEWS NEWS NEWS",
            300.0,
            150.0,
            [255, 255, 255],
            1.0,
            320.0..400.0,
        );
        let lit = |x: usize| (0..RASTER_H).any(|y| rgb[(y * RASTER_W + x) * 3] > 40);
        assert!(!(300..320).any(lit));
        assert!((320..400).any(lit));
        assert!(!(400..RASTER_W).any(lit));
        // And only around the baseline.
        let rows: Vec<usize> = (0..RASTER_H)
            .filter(|&y| (0..RASTER_W).any(|x| rgb[(y * RASTER_W + x) * 3] > 40))
            .collect();
        assert!(rows.iter().all(|&y| (136..=151).contains(&y)), "{rows:?}");
    }
}
