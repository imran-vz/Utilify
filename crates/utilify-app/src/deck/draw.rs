//! Everything the deck draws in one-bit dither: charts, gauges, the block
//! matrix, the switch, and the pixel numerals.
//!
//! A picture is drawn into a [`Canvas`] at one texel per dither cell and
//! shown with nearest-neighbour scaling, a texel covering 1 to 4 points,
//! so it is the same crisp picture at 1× and 2×. Pictures are alpha masks:
//! the element that shows one tints it, so a change of appearance redraws
//! nothing.
//!
//! [`Plates`] keeps one image per picture and redraws it only when what it
//! shows changed, which is what keeps a tick cheap: most ticks redraw the
//! network graph and nothing else. A picture is a shared [`Pixels`], so a
//! new one shows without the view running again ([`Plates::paint`]); the
//! same goes for the words a tick changes ([`Texts`]).

use rune::{Color, El, ImageFilter, LiveText, Pixels, el};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use utilify_core::dither::{self, Canvas};
use utilify_core::history::RatePoint;

/// A small, fast hasher for change detection: the deck hashes what it
/// shows on every snapshot, and SipHash's resistance to chosen inputs buys
/// nothing there.
#[derive(Default)]
pub struct Fx(u64);

impl Fx {
    #[inline]
    fn add(&mut self, word: u64) {
        let h = (self.0 ^ word).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = h ^ (h >> 29);
    }
}

impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        let (chunks, rest) = bytes.as_chunks::<8>();
        for c in chunks {
            self.add(u64::from_le_bytes(*c));
        }
        let mut last = [0u8; 8];
        last[..rest.len()].copy_from_slice(rest);
        // The length keeps "ab" + "" apart from "a" + "b".
        self.add(u64::from_le_bytes(last) ^ ((bytes.len() as u64) << 56));
    }

    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }

    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }

    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }

    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }

    fn write_i32(&mut self, i: i32) {
        self.add(i as u32 as u64);
    }

    fn write_i64(&mut self, i: i64) {
        self.add(i as u64);
    }
}

/// Rate samples by their bits, for a key: cheaper than any formatting.
pub fn hash_points(h: &mut impl Hasher, points: &[RatePoint]) {
    h.write_usize(points.len());
    for p in points {
        h.write_u64(p.down.to_bits());
        h.write_u64(p.up.to_bits());
    }
}

/// Below this peak a rate graph stays low, so idle chatter doesn't fill it
/// (the menu-bar strip uses the same floor).
pub const MIN_PEAK: f64 = utilify_core::strip::MIN_PEAK;

struct Entry {
    hash: u64,
    pixels: Pixels,
    /// The buffer the picture before this one was in, to draw the next
    /// one into.
    spare: Vec<u8>,
}

/// The deck's pictures, by name.
#[derive(Default)]
pub struct Plates {
    map: RefCell<HashMap<String, Entry>>,
    scratch: RefCell<Canvas>,
    /// Pictures drawn so far, for tests.
    drawn: Cell<u64>,
}

impl Plates {
    /// The picture called `id`, `w` by `h` texels of `cell` points, as an
    /// element of that size. `key` is everything `draw` depends on: the
    /// picture is drawn again only when it differs from last time.
    pub fn plate(
        &self,
        id: &str,
        cell: f32,
        w: i32,
        h: i32,
        key: impl Hash,
        tint: Color,
        draw: impl FnOnce(&mut Canvas),
    ) -> El {
        let (w, h) = (w.max(1), h.max(1));
        let pixels = self.paint(id, w, h, key, draw);
        el().size(w as f32 * cell, h as f32 * cell)
            .pixels(&pixels)
            .image_filter(ImageFilter::Nearest)
            .pixels_tint(tint)
            .a11y_hidden()
    }

    /// Bring the picture called `id` up to date without making an element:
    /// an element already showing it shows the new one at the next frame,
    /// with no view run. Returns its pixels.
    pub fn paint(
        &self,
        id: &str,
        w: i32,
        h: i32,
        key: impl Hash,
        draw: impl FnOnce(&mut Canvas),
    ) -> Pixels {
        let (w, h) = (w.max(1), h.max(1));
        let mut hasher = Fx::default();
        (w, h).hash(&mut hasher);
        key.hash(&mut hasher);
        let hash = hasher.finish();
        let mut map = self.map.borrow_mut();
        let entry = match map.get_mut(id) {
            Some(e) => e,
            None => map.entry(id.to_string()).or_insert(Entry {
                // Never equal to a real hash's first draw by accident.
                hash: !hash,
                pixels: Pixels::new(),
                spare: Vec::new(),
            }),
        };
        if entry.hash != hash {
            let mut canvas = self.scratch.borrow_mut();
            canvas.reset(w as u32, h as u32, 1);
            draw(&mut canvas);
            let mut rgba = std::mem::take(&mut entry.spare);
            canvas.to_rgba([255, 255, 255], 255, false, &mut rgba);
            entry.spare = entry.pixels.replace(w as u32, h as u32, rgba);
            entry.hash = hash;
            self.drawn.set(self.drawn.get() + 1);
        }
        entry.pixels.clone()
    }

    /// An element showing the picture called `id` (drawn with
    /// [`Plates::paint`]), `w` by `h` texels of `cell` points.
    pub fn show(&self, id: &str, cell: f32, w: i32, h: i32, tint: Color) -> El {
        let (w, h) = (w.max(1), h.max(1));
        let pixels = self
            .map
            .borrow()
            .get(id)
            .map_or_else(Pixels::new, |e| e.pixels.clone());
        el().size(w as f32 * cell, h as f32 * cell)
            .pixels(&pixels)
            .image_filter(ImageFilter::Nearest)
            .pixels_tint(tint)
            .a11y_hidden()
    }

    /// [`Plates::paint`] for [`Plates::text`].
    pub fn paint_text(&self, id: &str, text: &str) {
        let w = text_width(text).max(1);
        self.paint(id, w, GLYPH_H, text, |c| {
            put_text(c, 0, 0, text, 1);
        });
    }

    /// Text in the pixel face, a glyph pixel `cell` points wide.
    pub fn text(&self, id: &str, cell: f32, text: &str, tint: Color) -> El {
        let w = text_width(text).max(1);
        self.plate(id, cell, w, GLYPH_H, text, tint, |c| {
            put_text(c, 0, 0, text, 1);
        })
    }

    /// How many pictures have been drawn (not reused) so far.
    #[cfg(test)]
    pub fn drawn(&self) -> u64 {
        self.drawn.get()
    }

    /// Forget every picture, freeing their memory.
    #[cfg(test)]
    pub fn clear(&self) {
        self.map.borrow_mut().clear();
    }
}

pub const GLYPH_H: i32 = 7;

/// Words that change with the readings, by name: an element bound to one
/// ([`Texts::bind`]) shows each new value at the next frame without the
/// view running again, re-measured in place if its width changed.
#[derive(Default)]
pub struct Texts {
    map: RefCell<HashMap<String, LiveText>>,
}

impl Texts {
    /// Show `value` wherever `id` is bound.
    pub fn set(&self, id: &str, value: &str) -> LiveText {
        let mut map = self.map.borrow_mut();
        match map.get(id) {
            Some(t) => {
                t.set_instant(value);
                t.clone()
            }
            None => {
                let t = LiveText::new(value);
                map.insert(id.to_string(), t.clone());
                t
            }
        }
    }

    /// What `id` shows now (empty if it was never set).
    pub fn get(&self, id: &str) -> String {
        self.map
            .borrow()
            .get(id)
            .map_or_else(String::new, |t| t.get().to_string())
    }

    /// `el`, a text element showing `value`, bound to `id`.
    pub fn bind(&self, id: &str, value: &str, el: El) -> El {
        el.live_text_reflow(&self.set(id, value))
    }

    /// [`Texts::bind`] for text that keeps its box (truncated, or sized by
    /// its parent).
    pub fn bind_fixed(&self, id: &str, value: &str, el: El) -> El {
        el.live_text(&self.set(id, value))
    }
}

/// The deck's pixel face, the menu-bar strip's grown a full alphabet:
/// 7 rows per glyph, most significant bit leftmost, in the low `width`
/// bits of each row.
fn glyph(ch: char) -> (i32, [u8; 7]) {
    match ch {
        '0' => (5, [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e]),
        '1' => (5, [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e]),
        '2' => (5, [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f]),
        '3' => (5, [0x0e, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0e]),
        '4' => (5, [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02]),
        '5' => (5, [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e]),
        '6' => (5, [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e]),
        '7' => (5, [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08]),
        '8' => (5, [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e]),
        '9' => (5, [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c]),
        'A' => (5, [0x0e, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11]),
        'B' => (5, [0x1e, 0x11, 0x11, 0x1e, 0x11, 0x11, 0x1e]),
        'C' => (5, [0x0e, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0e]),
        'D' => (5, [0x1e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1e]),
        'E' => (5, [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x1f]),
        'F' => (5, [0x1f, 0x10, 0x10, 0x1e, 0x10, 0x10, 0x10]),
        'G' => (5, [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0e]),
        'H' => (5, [0x11, 0x11, 0x11, 0x1f, 0x11, 0x11, 0x11]),
        'I' => (3, [0x07, 0x02, 0x02, 0x02, 0x02, 0x02, 0x07]),
        'J' => (5, [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0c]),
        'K' => (5, [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]),
        'L' => (5, [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1f]),
        'M' => (5, [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11]),
        'N' => (5, [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11]),
        'O' => (5, [0x0e, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e]),
        'P' => (5, [0x1e, 0x11, 0x11, 0x1e, 0x10, 0x10, 0x10]),
        'Q' => (5, [0x0e, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0d]),
        'R' => (5, [0x1e, 0x11, 0x11, 0x1e, 0x14, 0x12, 0x11]),
        'S' => (5, [0x0f, 0x10, 0x10, 0x0e, 0x01, 0x01, 0x1e]),
        'T' => (5, [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
        'U' => (5, [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0e]),
        'V' => (5, [0x11, 0x11, 0x11, 0x11, 0x11, 0x0a, 0x04]),
        'W' => (5, [0x11, 0x11, 0x11, 0x15, 0x15, 0x1b, 0x11]),
        'X' => (5, [0x11, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x11]),
        'Y' => (5, [0x11, 0x11, 0x0a, 0x04, 0x04, 0x04, 0x04]),
        'Z' => (5, [0x1f, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1f]),
        '-' => (4, [0x00, 0x00, 0x00, 0x0f, 0x00, 0x00, 0x00]),
        '+' => (5, [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00]),
        '.' => (1, [0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01]),
        ':' => (1, [0x00, 0x01, 0x01, 0x00, 0x01, 0x01, 0x00]),
        '/' => (5, [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10]),
        '%' => (5, [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03]),
        '°' => (3, [0x02, 0x05, 0x02, 0x00, 0x00, 0x00, 0x00]),
        '!' => (1, [0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x01]),
        '<' => (4, [0x01, 0x02, 0x04, 0x08, 0x04, 0x02, 0x01]),
        '>' => (4, [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08]),
        '↓' => (5, [0x04, 0x04, 0x04, 0x04, 0x15, 0x0e, 0x04]),
        '↑' => (5, [0x04, 0x0e, 0x15, 0x04, 0x04, 0x04, 0x04]),
        '∞' => (7, [0x00, 0x00, 0x36, 0x49, 0x49, 0x36, 0x00]),
        // A tick, for "done" and "on".
        '✓' => (5, [0x00, 0x01, 0x01, 0x02, 0x12, 0x0c, 0x04]),
        '×' => (5, [0x00, 0x11, 0x0a, 0x04, 0x0a, 0x11, 0x00]),
        _ => (3, [0; 7]),
    }
}

/// Width in texels of `text` at scale 1, a texel between glyphs.
pub fn text_width(text: &str) -> i32 {
    let n = text.chars().count() as i32;
    text.chars().map(|c| glyph(c).0).sum::<i32>() + (n - 1).max(0)
}

/// Draw `text` with its top-left at (`x`, `y`), a glyph pixel `scale`
/// texels wide. Returns the x after the last glyph.
pub fn put_text(c: &mut Canvas, x: i32, y: i32, text: &str, scale: i32) -> i32 {
    put_text_value(c, x, y, text, scale, 255)
}

/// [`put_text`] in paper instead of ink, for text over a solid shape.
pub fn cut_text(c: &mut Canvas, x: i32, y: i32, text: &str, scale: i32) -> i32 {
    put_text_value(c, x, y, text, scale, 0)
}

fn put_text_value(c: &mut Canvas, x: i32, y: i32, text: &str, scale: i32, value: u8) -> i32 {
    let mut pen = x;
    for ch in text.chars() {
        let (w, rows) = glyph(ch);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..w {
                if bits >> (w - 1 - col) & 1 == 1 {
                    c.set(
                        pen + col * scale,
                        y + row as i32 * scale,
                        scale,
                        scale,
                        value,
                    );
                }
            }
        }
        pen += (w + 1) * scale;
    }
    pen - scale
}

/// A level bar, read like the strip's: solid is the value, dots the rest.
pub fn level_bar(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, level: f32) {
    let on = (level.clamp(0.0, 1.0) * w as f32).round() as i32;
    c.shade(x + on, y, w - on, h, 0.25);
    c.fill(x, y, on, h);
}

/// [`level_bar`] with a notch cut where `mark` (0..=1) falls, for a target
/// or a threshold.
pub fn level_bar_marked(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, level: f32, mark: f32) {
    level_bar(c, x, y, w, h, level);
    let at = x + ((mark.clamp(0.0, 1.0) * (w - 1) as f32).round() as i32);
    c.invert(at, y, 1, h);
}

/// Peaks of a window of rate samples, (download, upload), at least
/// [`MIN_PEAK`] each.
pub fn peaks(points: &[RatePoint]) -> (f64, f64) {
    points.iter().fold((MIN_PEAK, MIN_PEAK), |(d, u), p| {
        (d.max(p.down), u.max(p.up))
    })
}

/// The newest samples that fit a graph `w` texels wide at `col` texels a
/// sample.
pub fn window(points: &[RatePoint], w: i32, col: i32) -> &[RatePoint] {
    let n = (w / col.max(1)).max(0) as usize;
    &points[points.len().saturating_sub(n)..]
}

/// The row the network graph's baseline sits on, `split` of the way down
/// a graph `h` texels tall.
pub fn graph_base(h: i32, split: f32) -> i32 {
    ((h as f32 * split).round() as i32).clamp(1, (h - 2).max(1))
}

/// Which half of the network graph a picture holds, so each can wear its
/// own colour: download with the top rail and the baseline, upload with
/// the bottom rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Half {
    Down,
    Up,
}

impl Half {
    /// The rows of a graph `h` tall this half covers: (first, count).
    pub fn rows(self, h: i32, split: f32) -> (i32, i32) {
        let base = graph_base(h, split);
        match self {
            Half::Down => (0, base + 1),
            Half::Up => (base + 1, h - base - 1),
        }
    }
}

/// The network graph: download rises from a baseline, upload hangs under
/// it, each scaled to its own peak. `split` is the share of the height
/// download gets. The newest sample sits at the right edge; a graph still
/// filling up shows a dotted baseline where it has nothing yet. Draws the
/// rows of `half` (see [`Half::rows`]) into a canvas that tall.
pub fn rate_graph(
    c: &mut Canvas,
    w: i32,
    h: i32,
    points: &[RatePoint],
    col: i32,
    split: f32,
    half: Half,
) {
    let col = col.max(1);
    let pts = window(points, w, col);
    let (down_peak, up_peak) = peaks(pts);
    let base = graph_base(h, split);
    let (rise, drop) = (base, h - base - 1);
    let x0 = w - pts.len() as i32 * col;
    let (span, peak) = match half {
        Half::Down => (rise, down_peak),
        Half::Up => (drop, up_peak),
    };
    // Each bar's height, and the shade of each of its rows counted from
    // the end that carries the line: densest there, thinning away from it.
    let bars: Vec<i32> = pts
        .iter()
        .map(|p| {
            let v = match half {
                Half::Down => p.down,
                Half::Up => p.up,
            };
            ((v / peak).clamp(0.0, 1.0) * span as f64).round() as i32
        })
        .collect();
    let cuts: Vec<u8> = (0..span)
        .map(|d| {
            let t = d as f32 / span as f32;
            dither::cut(match half {
                Half::Down => (0.82 - 0.95 * t).max(0.16),
                Half::Up => (0.5 - 0.6 * t).max(0.12),
            })
        })
        .collect();
    match half {
        Half::Down => {
            for x in (0..w).step_by(4) {
                c.fill(x, 0, 1, 1);
            }
            for x in (0..x0).step_by(2) {
                c.fill(x, base, 1, 1);
            }
            c.fill(x0, base, w - x0, 1);
        }
        Half::Up => {
            for x in (0..w).step_by(4) {
                c.fill(x, drop - 1, 1, 1);
            }
        }
    }
    // The bars, each down its own columns: download's from the line at its
    // top to the baseline, upload's from the canvas's top to the line at
    // its foot.
    let stride = c.width as usize;
    let cell = c.cell as usize;
    let right = w.min(c.width as i32);
    let height = c.height as i32;
    // The dither matrix's column for each x and row for each y, looked up
    // rather than divided out per pixel.
    let mx: Vec<usize> = (0..stride).map(|x| (x / cell) & 7).collect();
    let my: Vec<usize> = (0..height as usize).map(|y| ((y / cell) & 7) * 8).collect();
    for (i, &bar) in bars.iter().enumerate() {
        let left = (x0 + i as i32 * col).max(0) as usize;
        let end = (x0 + (i as i32 + 1) * col).min(right);
        if bar == 0 || left as i32 >= end {
            continue;
        }
        let end = end as usize;
        let (first, last) = match half {
            Half::Down => (base - bar, base),
            Half::Up => (0, bar),
        };
        for r in first.max(0)..last.min(height) {
            let from_line = match half {
                Half::Down => r - first,
                Half::Up => bar - 1 - r,
            };
            let k = if from_line == 0 {
                65
            } else {
                cuts[from_line as usize]
            };
            let bayer = &dither::BAYER8[my[r as usize]..][..8];
            let at = r as usize * stride;
            for (v, &m) in c.a[at + left..at + end].iter_mut().zip(&mx[left..end]) {
                *v = if bayer[m] < k { 255 } else { 0 };
            }
        }
    }
}

/// A small download-only graph for the rail.
pub fn rate_spark(c: &mut Canvas, w: i32, h: i32, points: &[RatePoint]) {
    let pts = window(points, w, 1);
    let (peak, _) = peaks(pts);
    let x0 = w - pts.len() as i32;
    for x in (0..x0).step_by(2) {
        c.fill(x, h - 1, 1, 1);
    }
    for (i, p) in pts.iter().enumerate() {
        let x = x0 + i as i32;
        let bar = ((p.down / peak).clamp(0.0, 1.0) * (h - 1) as f64).round() as i32;
        c.shade(x, h - 1 - bar, 1, bar, 0.5);
        c.fill(x, h - 1 - bar, 1, 1);
    }
}

/// Which ink a layer of the block matrix is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Layer {
    Ink,
    /// Used space past the critical mark.
    Accent,
}

/// The shape of a block matrix: `cols` by `rows` blocks of `size` texels,
/// `gap` apart. The volume fills it column by column from the left, so it
/// still reads as a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Matrix {
    pub cols: i32,
    pub rows: i32,
    pub size: i32,
    pub gap: i32,
}

impl Matrix {
    pub fn width(self) -> i32 {
        self.cols * (self.size + self.gap) - self.gap
    }

    pub fn height(self) -> i32 {
        self.rows * (self.size + self.gap) - self.gap
    }

    pub fn blocks(self) -> i32 {
        self.cols * self.rows
    }
}

/// The volume as blocks: used space solid, the block being filled dithered
/// by how full it is, free space one dot a block. Free blocks past the
/// warning mark carry five dots, past the critical mark an outline, so the
/// zones show before the disk reaches them.
pub fn block_matrix(c: &mut Canvas, m: Matrix, used: f64, warn: f64, critical: f64, layer: Layer) {
    let n = m.blocks() as f64;
    let pitch = m.size + m.gap;
    let mid = m.size / 2;
    for i in 0..m.blocks() {
        let (x, y) = ((i / m.rows) * pitch, (i % m.rows) * pitch);
        let from = i as f64 / n;
        let fill = ((used - from) * n).clamp(0.0, 1.0);
        let zone = if from >= critical {
            2
        } else if from >= warn {
            1
        } else {
            0
        };
        let accent = zone == 2 && fill > 0.0;
        if (layer == Layer::Accent) != accent {
            continue;
        }
        if fill >= 1.0 {
            c.fill(x, y, m.size, m.size);
        } else if fill > 0.0 {
            c.shade(x, y, m.size, m.size, (fill as f32).max(0.2));
            c.fill(x, y, m.size, 1);
            c.fill(x, y, 1, m.size);
        } else {
            match zone {
                0 => c.fill(x + mid, y + mid, 1, 1),
                1 => {
                    c.fill(x + mid, y + mid, 1, 1);
                    for (dx, dy) in [(0, 0), (m.size - 1, 0), (0, m.size - 1)] {
                        c.fill(x + dx, y + dy, 1, 1);
                    }
                    c.fill(x + m.size - 1, y + m.size - 1, 1, 1);
                }
                _ => {
                    c.fill(x, y, m.size, m.size);
                    c.set(x + 1, y + 1, m.size - 2, m.size - 2, 0);
                }
            }
        }
    }
}

/// The big switch: a framed track with a ribbed block that sits left for
/// off and right for on, and the state spelled out in the room left over.
pub fn switch(c: &mut Canvas, w: i32, h: i32, on: bool) {
    switch_labelled(c, w, h, on, if on { "ON" } else { "OFF" });
}

/// [`switch`] with the state spelled the caller's way.
pub fn switch_labelled(c: &mut Canvas, w: i32, h: i32, on: bool, label: &str) {
    c.fill(0, 0, w, h);
    c.set(1, 1, w - 2, h - 2, 0);
    c.shade(2, 2, w - 4, h - 4, if on { 0.5 } else { 0.125 });
    let knob_w = (w * 2 / 5).max(8);
    let knob_x = if on { w - 3 - knob_w } else { 3 };
    c.set(knob_x - 1, 2, knob_w + 2, h - 4, 0);
    c.fill(knob_x, 3, knob_w, h - 6);
    // Grip ribs, cut out of the block.
    let ribs = 5;
    let start = knob_x + knob_w / 2 - (ribs * 2 - 1) / 2;
    for r in 0..ribs {
        c.set(start + r * 2, 6, 1, h - 12, 0);
    }
    let scale = if h >= 24 { 2 } else { 1 };
    let (tw, th) = (text_width(label) * scale, GLYPH_H * scale);
    let room_x = if on { 3 } else { knob_x + knob_w + 1 };
    let room_w = w - 6 - knob_w - 1;
    let (tx, ty) = (room_x + (room_w - tw) / 2, (h - th) / 2);
    c.set(
        tx - 2 * scale,
        ty - 2 * scale,
        tw + 4 * scale,
        th + 4 * scale,
        0,
    );
    put_text(c, tx, ty, label, scale);
}

/// Used space over time: an area under a one-texel line, the straight
/// trend from first to last dashed across it, and a marker column at
/// `hover`. `points` are in texels from the top-left, oldest first.
pub fn history_chart(c: &mut Canvas, w: i32, h: i32, points: &[(f32, f32)], hover: Option<usize>) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let mut seg = 0;
    let mut prev: Option<i32> = None;
    for x in 0..w {
        let fx = x as f32;
        if fx < first.0 - 0.5 || fx > last.0 + 0.5 {
            continue;
        }
        while seg + 1 < points.len() - 1 && points[seg + 1].0 < fx {
            seg += 1;
        }
        let (a, b) = (points[seg], points[(seg + 1).min(points.len() - 1)]);
        let t = if b.0 > a.0 {
            ((fx - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let y = ((a.1 + (b.1 - a.1) * t).round() as i32).clamp(0, h - 1);
        c.shade_with(x, y, 1, h - y, |_, py| {
            (0.6 - 0.9 * py as f32 / h as f32).max(0.125)
        });
        // Join steep steps so the line never breaks.
        let (top, bottom) = match prev {
            Some(p) if p < y => (p + 1, y),
            Some(p) if p > y => (y, p - 1),
            _ => (y, y),
        };
        c.fill(x, top, 1, bottom - top + 1);
        prev = Some(y);
    }
    let run = (last.0 - first.0).max(1.0);
    for x in (first.0.round() as i32)..=(last.0.round() as i32) {
        if x.rem_euclid(4) < 2 {
            let t = (x as f32 - first.0) / run;
            let y = (first.1 + (last.1 - first.1) * t).round() as i32;
            c.invert(x, y, 1, 1);
        }
    }
    if let Some(p) = hover.and_then(|i| points.get(i)) {
        c.invert(p.0.round() as i32, 0, 1, h);
    }
}

/// A small two-state switch for settings rows, 14 by 7 texels.
pub fn toggle(c: &mut Canvas, on: bool) {
    c.fill(0, 0, 14, 7);
    c.set(1, 1, 12, 5, 0);
    if on {
        c.shade(2, 2, 5, 3, 0.5);
        c.fill(8, 2, 4, 3);
    } else {
        c.fill(2, 2, 4, 3);
        c.set(3, 3, 2, 1, 0);
    }
}

/// A fading field of dots, behind an empty state.
pub fn fog(c: &mut Canvas, w: i32, h: i32) {
    c.shade_with(0, 0, w, h, |_, py| 0.02 + 0.28 * py as f32 / h as f32);
}

/// A small battery: an outline, its cap, and the charge inside.
pub fn battery(c: &mut Canvas, level: f32) {
    c.fill(0, 0, 12, 7);
    c.set(1, 1, 10, 5, 0);
    c.fill(12, 2, 1, 3);
    let on = (level.clamp(0.0, 1.0) * 8.0).round() as i32;
    c.fill(2, 2, on, 3);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink(c: &Canvas) -> usize {
        c.a.iter().filter(|&&v| v == 255).count()
    }

    #[test]
    fn a_plate_is_drawn_once_per_content() {
        let plates = Plates::default();
        let draw = |key: u32| {
            plates.plate("p", 2.0, 8, 8, key, Color::WHITE, |c| c.fill(0, 0, 4, 4));
        };
        draw(1);
        draw(1);
        assert_eq!(plates.drawn(), 1);
        draw(2);
        assert_eq!(plates.drawn(), 2);
        plates.text("t", 1.0, "42", Color::WHITE);
        plates.text("t", 1.0, "42", Color::WHITE);
        assert_eq!(plates.drawn(), 3);
    }

    #[test]
    fn text_width_matches_what_is_drawn() {
        assert_eq!(text_width(""), 0);
        assert_eq!(text_width("0"), 5);
        assert_eq!(text_width("1.5"), 5 + 1 + 1 + 1 + 5);
        let mut c = Canvas::new(40, 7, 1);
        let end = put_text(&mut c, 0, 0, "1.5", 1);
        assert_eq!(end, text_width("1.5"));
        assert!(
            c.a.chunks(40)
                .all(|row| row[end as usize..].iter().all(|&v| v == 0))
        );
        // Twice the scale, four times the ink.
        let mut one = Canvas::new(40, 14, 1);
        put_text(&mut one, 0, 0, "8", 1);
        let mut two = Canvas::new(40, 14, 1);
        put_text(&mut two, 0, 0, "8", 2);
        assert_eq!(ink(&two), 4 * ink(&one));
    }

    #[test]
    fn level_bar_is_solid_up_to_the_value() {
        let mut c = Canvas::new(20, 2, 1);
        level_bar(&mut c, 0, 0, 20, 2, 0.5);
        assert!(c.a[..10].iter().all(|&v| v == 255));
        assert!(c.a[10..20].iter().any(|&v| v == 0));
        let mut full = Canvas::new(20, 2, 1);
        level_bar(&mut full, 0, 0, 20, 2, 7.0);
        assert_eq!(ink(&full), 40);
    }

    /// The graph as it was drawn before it was drawn a row at a time.
    fn rate_graph_reference(
        c: &mut Canvas,
        w: i32,
        h: i32,
        points: &[RatePoint],
        col: i32,
        split: f32,
        half: Half,
    ) {
        let col = col.max(1);
        let pts = window(points, w, col);
        let (down_peak, up_peak) = peaks(pts);
        let base = graph_base(h, split);
        let (rise, drop) = (base, h - base - 1);
        let dy = -half.rows(h, split).0;
        let x0 = w - pts.len() as i32 * col;
        match half {
            Half::Down => {
                for x in (0..w).step_by(4) {
                    c.fill(x, 0, 1, 1);
                }
                for x in (0..x0).step_by(2) {
                    c.fill(x, base, 1, 1);
                }
                c.fill(x0, base, w - x0, 1);
                for (i, p) in pts.iter().enumerate() {
                    let x = x0 + i as i32 * col;
                    let bar = ((p.down / down_peak).clamp(0.0, 1.0) * rise as f64).round() as i32;
                    if bar > 0 {
                        let top = base - bar;
                        // Densest under the line, thinning towards the baseline.
                        c.shade_with(x, top, col, bar, |_, py| {
                            (0.82 - 0.95 * py as f32 / rise as f32).max(0.16)
                        });
                        c.fill(x, top, col, 1);
                    }
                }
            }
            Half::Up => {
                for x in (0..w).step_by(4) {
                    c.fill(x, h - 1 + dy, 1, 1);
                }
                for (i, p) in pts.iter().enumerate() {
                    let x = x0 + i as i32 * col;
                    let bar = ((p.up / up_peak).clamp(0.0, 1.0) * drop as f64).round() as i32;
                    if bar > 0 {
                        c.shade_with(x, base + 1 + dy, col, bar, |_, py| {
                            (0.5 - 0.6 * (bar - 1 - py) as f32 / drop as f32).max(0.12)
                        });
                        c.fill(x, base + bar + dy, col, 1);
                    }
                }
            }
        }
    }

    #[test]
    fn rate_graph_draws_what_it_drew_a_bar_at_a_time() {
        let mut seed = 7u64;
        let mut next = move || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as f64 / (1u64 << 31) as f64
        };
        for (w, h, n, col) in [
            (60, 30, 10, 2),
            (133, 88, 150, 1),
            (101, 41, 150, 2),
            (9, 5, 3, 3),
            (40, 3, 50, 1),
        ] {
            let pts: Vec<RatePoint> = (0..n)
                .map(|_| RatePoint {
                    down: next() * 4e6,
                    up: next() * 5e5,
                })
                .collect();
            for split in [0.5, 0.7] {
                for half in [Half::Down, Half::Up] {
                    let (_, rows) = half.rows(h, split);
                    let mut a = Canvas::new(w as u32, rows as u32, 1);
                    let mut b = a.clone();
                    rate_graph(&mut a, w, h, &pts, col, split, half);
                    rate_graph_reference(&mut b, w, h, &pts, col, split, half);
                    assert_eq!(a, b, "{w}x{h} col {col} split {split} {half:?}");
                }
            }
        }
    }

    #[test]
    fn rate_graph_fills_from_the_right() {
        let pts = vec![RatePoint { down: 1e6, up: 2e5 }; 10];
        let (_, down_h) = Half::Down.rows(30, 0.7);
        let (up_at, up_h) = Half::Up.rows(30, 0.7);
        assert_eq!((down_h, up_at + up_h), (up_at, 30));
        let mut down = Canvas::new(60, down_h as u32, 1);
        rate_graph(&mut down, 60, 30, &pts, 2, 0.7, Half::Down);
        let mut up = Canvas::new(60, up_h as u32, 1);
        rate_graph(&mut up, 60, 30, &pts, 2, 0.7, Half::Up);
        let column = |x: usize| {
            (0..down_h as usize)
                .filter(|y| down.a[y * 60 + x] == 255)
                .count()
                + (0..up_h as usize)
                    .filter(|y| up.a[y * 60 + x] == 255)
                    .count()
        };
        // Sampled columns carry the area; unsampled ones only rails and dots.
        assert!(column(59) > 8);
        assert!(column(10) <= 3);
        assert_eq!(window(&pts, 8, 2).len(), 4);
        assert_eq!(peaks(&[]), (MIN_PEAK, MIN_PEAK));
    }

    #[test]
    fn block_matrix_splits_ink_and_accent_at_the_critical_mark() {
        let m = Matrix {
            cols: 10,
            rows: 2,
            size: 5,
            gap: 1,
        };
        assert_eq!((m.width(), m.height(), m.blocks()), (59, 11, 20));
        let draw = |used: f64, layer| {
            let mut c = Canvas::new(59, 11, 1);
            block_matrix(&mut c, m, used, 0.8, 0.9, layer);
            c
        };
        // Half full: ten solid blocks in ink, nothing in the accent.
        let half = draw(0.5, Layer::Ink);
        assert!(ink(&half) >= 10 * 25);
        assert_eq!(ink(&draw(0.5, Layer::Accent)), 0);
        // Full: the last two blocks (90% on) move to the accent layer.
        assert_eq!(ink(&draw(1.0, Layer::Accent)), 2 * 25);
        assert_eq!(ink(&draw(1.0, Layer::Ink)), 18 * 25);
    }

    #[test]
    fn the_switch_moves_its_block() {
        let centre = |on: bool| {
            let mut c = Canvas::new(100, 28, 1);
            switch(&mut c, 100, 28, on);
            let row = &c.a[14 * 100..15 * 100];
            let xs: Vec<usize> = (0..100).filter(|&x| row[x] == 255).collect();
            xs.iter().sum::<usize>() / xs.len()
        };
        assert!(centre(false) < 50);
        assert!(centre(true) > 50);
    }

    #[test]
    fn history_chart_draws_inside_its_box() {
        let pts = [(0.0, 20.0), (30.0, 10.0), (59.0, 2.0)];
        let mut c = Canvas::new(60, 24, 1);
        history_chart(&mut c, 60, 24, &pts, Some(1));
        assert!(ink(&c) > 100);
        history_chart(&mut c, 60, 24, &[], None);
    }
}
