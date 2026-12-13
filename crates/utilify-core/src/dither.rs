//! One-bit drawing with ordered dither: the look shared by the menu-bar
//! strip and the dashboard's charts.
//!
//! A [`Canvas`] is an 8-bit coverage buffer. Shapes are drawn fully on or
//! off; shades come from Bayer patterns, never from partial alpha (text is
//! the one exception, so small type stays readable). Patterns sit on a grid
//! of `cell`-pixel cells shared by the whole canvas, so neighbouring shapes
//! line up, and a canvas drawn at 2× with `cell = 2` shows the same pattern
//! as one at 1×.

/// 4×4 Bayer matrix, values 0..16, row-major.
pub const BAYER4: [u8; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];

/// 8×8 Bayer matrix, values 0..64, row-major.
pub const BAYER8: [u8; 64] = [
    0, 32, 8, 40, 2, 34, 10, 42, 48, 16, 56, 24, 50, 18, 58, 26, 12, 44, 4, 36, 14, 46, 6, 38, 60,
    28, 52, 20, 62, 30, 54, 22, 3, 35, 11, 43, 1, 33, 9, 41, 51, 19, 59, 27, 49, 17, 57, 25, 15,
    47, 7, 39, 13, 45, 5, 37, 63, 31, 55, 23, 61, 29, 53, 21,
];

/// Whether the cell at (`cx`, `cy`) is inked at shade `level` (0 = none,
/// 1 = all), using the 8×8 matrix: 65 distinct shades.
#[inline]
pub fn inked(cx: u32, cy: u32, level: f32) -> bool {
    let t = BAYER8[((cy & 7) * 8 + (cx & 7)) as usize] as f32;
    level * 64.0 > t + 0.5
}

/// How many of the 8×8 matrix's values a shade at `level` inks: the cell
/// at (`cx`, `cy`) is inked when its matrix value is below this, exactly as
/// [`inked`] decides. Worked out once per shade, it leaves one comparison
/// per pixel.
#[inline]
pub fn cut(level: f32) -> u8 {
    (level * 64.0 - 0.5).ceil().clamp(0.0, 64.0) as u8
}

/// An 8-bit coverage image: 0 is empty, 255 is full ink.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    /// Pixels per dither cell (at least 1).
    pub cell: u32,
    pub a: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, cell: u32) -> Self {
        Self {
            width,
            height,
            cell: cell.max(1),
            a: vec![0; (width * height) as usize],
        }
    }

    /// Empty the canvas, changing its size if asked. Keeps the allocation.
    pub fn reset(&mut self, width: u32, height: u32, cell: u32) {
        self.width = width;
        self.height = height;
        self.cell = cell.max(1);
        self.a.clear();
        self.a.resize((width * height) as usize, 0);
    }

    /// The part of a rectangle that is on the canvas, as
    /// (x0, y0, x1, y1), or `None` when it's empty.
    fn clip(&self, x: i32, y: i32, w: i32, h: i32) -> Option<(usize, usize, usize, usize)> {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        (x0 < x1 && y0 < y1).then_some((x0 as usize, y0 as usize, x1 as usize, y1 as usize))
    }

    /// A solid rectangle.
    pub fn fill(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.set(x, y, w, h, 255);
    }

    /// A rectangle of one coverage value (0 erases).
    pub fn set(&mut self, x: i32, y: i32, w: i32, h: i32, value: u8) {
        let Some((x0, y0, x1, y1)) = self.clip(x, y, w, h) else {
            return;
        };
        let stride = self.width as usize;
        for row in y0..y1 {
            self.a[row * stride + x0..row * stride + x1].fill(value);
        }
    }

    /// A rectangle shaded at `level` with the canvas's dither grid.
    pub fn shade(&mut self, x: i32, y: i32, w: i32, h: i32, level: f32) {
        self.shade_with(x, y, w, h, |_, _| level);
    }

    /// A rectangle whose shade varies: `level(px, py)` gets positions
    /// relative to the rectangle's corner, in pixels, and is asked once per
    /// pixel.
    pub fn shade_with(&mut self, x: i32, y: i32, w: i32, h: i32, level: impl Fn(i32, i32) -> f32) {
        let Some((x0, y0, x1, y1)) = self.clip(x, y, w, h) else {
            return;
        };
        let stride = self.width as usize;
        let cell = self.cell as usize;
        for row in y0..y1 {
            let cy = (row / cell) as u32;
            for col in x0..x1 {
                let l = level(col as i32 - x, row as i32 - y);
                self.a[row * stride + col] = if inked((col / cell) as u32, cy, l) {
                    255
                } else {
                    0
                };
            }
        }
    }

    /// Flip a rectangle: ink becomes paper and paper ink, so a line stays
    /// visible over both.
    pub fn invert(&mut self, x: i32, y: i32, w: i32, h: i32) {
        let Some((x0, y0, x1, y1)) = self.clip(x, y, w, h) else {
            return;
        };
        let stride = self.width as usize;
        for row in y0..y1 {
            for v in &mut self.a[row * stride + x0..row * stride + x1] {
                *v = 255 - *v;
            }
        }
    }

    /// Lay a coverage bitmap (a glyph) over the canvas, keeping the darker
    /// of the two at each pixel. `scale` (0..=255) thins it.
    pub fn stamp(&mut self, x: i32, y: i32, w: usize, h: usize, coverage: &[u8], scale: u8) {
        let stride = self.width as usize;
        for row in 0..h {
            let py = y + row as i32;
            if py < 0 || py >= self.height as i32 {
                continue;
            }
            for col in 0..w {
                let px = x + col as i32;
                if px < 0 || px >= self.width as i32 {
                    continue;
                }
                let c = (coverage[row * w + col] as u32 * scale as u32 / 255) as u8;
                let at = &mut self.a[py as usize * stride + px as usize];
                *at = (*at).max(c);
            }
        }
    }

    /// The canvas as RGBA in one ink colour. `premultiplied` is what Core
    /// Animation wants; straight alpha is what image APIs want.
    pub fn to_rgba(&self, ink: [u8; 3], opacity: u8, premultiplied: bool, out: &mut Vec<u8>) {
        // Every coverage value maps to one pixel: work the 256 out once
        // and copy, rather than multiply per pixel.
        let mut lut = [[0u8; 4]; 256];
        for (v, px) in lut.iter_mut().enumerate() {
            let a = (v as u32 * opacity as u32 / 255) as u8;
            *px = if premultiplied {
                let m = |c: u8| (c as u32 * a as u32 / 255) as u8;
                [m(ink[0]), m(ink[1]), m(ink[2]), a]
            } else {
                [ink[0], ink[1], ink[2], a]
            };
        }
        out.clear();
        out.resize(self.a.len() * 4, 0);
        for (px, &a) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.a) {
            px.copy_from_slice(&lut[a as usize]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cut_inks_exactly_what_inked_does() {
        for i in 0..=1000 {
            let level = i as f32 / 1000.0 * 1.2 - 0.1;
            let k = cut(level);
            for cy in 0..8 {
                for cx in 0..8 {
                    let t = BAYER8[(cy * 8 + cx) as usize];
                    assert_eq!(t < k, inked(cx, cy, level), "level {level}");
                }
            }
        }
    }

    #[test]
    fn shades_ink_the_right_share_of_cells() {
        for (level, want) in [(0.0, 0), (0.25, 16), (0.5, 32), (0.75, 48), (1.0, 64)] {
            let n = (0..8)
                .flat_map(|y| (0..8).map(move |x| (x, y)))
                .filter(|&(x, y)| inked(x, y, level))
                .count();
            assert_eq!(n, want, "level {level}");
        }
    }

    #[test]
    fn a_darker_shade_keeps_every_cell_of_a_lighter_one() {
        for y in 0..8 {
            for x in 0..8 {
                if inked(x, y, 0.3) {
                    assert!(inked(x, y, 0.6));
                }
            }
        }
    }

    #[test]
    fn cells_double_at_twice_the_scale() {
        let mut one = Canvas::new(8, 8, 1);
        one.shade(0, 0, 8, 8, 0.4);
        let mut two = Canvas::new(16, 16, 2);
        two.shade(0, 0, 16, 16, 0.4);
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(two.a[y * 16 + x], one.a[(y / 2) * 8 + x / 2]);
            }
        }
    }

    #[test]
    fn drawing_off_the_edge_is_clipped() {
        let mut c = Canvas::new(4, 4, 1);
        c.fill(-2, -2, 4, 4);
        c.invert(3, 3, 10, 10);
        assert_eq!(c.a.iter().filter(|&&v| v == 255).count(), 4 + 1);
        c.stamp(3, 3, 2, 2, &[9, 9, 9, 9], 255);
        assert_eq!(c.a[15], 255);
    }

    #[test]
    fn rgba_premultiplies_when_asked() {
        let mut c = Canvas::new(2, 1, 1);
        c.a = vec![255, 128];
        let mut out = Vec::new();
        c.to_rgba([255, 255, 255], 255, true, &mut out);
        assert_eq!(out, [255, 255, 255, 255, 128, 128, 128, 128]);
        c.to_rgba([0, 0, 0], 255, false, &mut out);
        assert_eq!(out, [0, 0, 0, 255, 0, 0, 0, 128]);
    }
}
