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
//! network graph and nothing else.

use rune::{Color, El, ImageFilter, Pixels, el};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use utilify_core::dither::Canvas;
use utilify_core::history::RatePoint;

/// Below this peak a rate graph stays low, so idle chatter doesn't fill it
/// (the menu-bar strip uses the same floor).
pub const MIN_PEAK: f64 = utilify_core::strip::MIN_PEAK;

struct Entry {
    hash: u64,
    pixels: Pixels,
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
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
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
            }),
        };
        if entry.hash != hash {
            let mut canvas = self.scratch.borrow_mut();
            canvas.reset(w as u32, h as u32, 1);
            draw(&mut canvas);
            let mut rgba = Vec::new();
            canvas.to_rgba([255, 255, 255], 255, false, &mut rgba);
            entry.pixels.set(w as u32, h as u32, rgba);
            entry.hash = hash;
            self.drawn.set(self.drawn.get() + 1);
        }
        el().size(w as f32 * cell, h as f32 * cell)
            .pixels(&entry.pixels)
            .image_filter(ImageFilter::Nearest)
            .pixels_tint(tint)
            .a11y_hidden()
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

/// The network graph: download rises from a baseline, upload hangs under
/// it, each scaled to its own peak. `split` is the share of the height
/// download gets. The newest sample sits at the right edge; a graph still
/// filling up shows a dotted baseline where it has nothing yet.
pub fn rate_graph(c: &mut Canvas, w: i32, h: i32, points: &[RatePoint], col: i32, split: f32) {
    let col = col.max(1);
    let pts = window(points, w, col);
    let (down_peak, up_peak) = peaks(pts);
    let base = ((h as f32 * split).round() as i32).clamp(1, h - 2);
    let (rise, drop) = (base, h - base - 1);
    // The two peaks, as dotted rails.
    for x in (0..w).step_by(4) {
        c.fill(x, 0, 1, 1);
        c.fill(x, h - 1, 1, 1);
    }
    let x0 = w - pts.len() as i32 * col;
    for x in (0..x0).step_by(2) {
        c.fill(x, base, 1, 1);
    }
    c.fill(x0, base, w - x0, 1);
    for (i, p) in pts.iter().enumerate() {
        let x = x0 + i as i32 * col;
        let up_h = ((p.down / down_peak).clamp(0.0, 1.0) * rise as f64).round() as i32;
        if up_h > 0 {
            let top = base - up_h;
            // Densest under the line, thinning towards the baseline.
            c.shade_with(x, top, col, up_h, |_, py| {
                (0.82 - 0.95 * py as f32 / rise as f32).max(0.16)
            });
            c.fill(x, top, col, 1);
        }
        let down_h = ((p.up / up_peak).clamp(0.0, 1.0) * drop as f64).round() as i32;
        if down_h > 0 {
            c.shade_with(x, base + 1, col, down_h, |_, py| {
                (0.5 - 0.6 * (down_h - 1 - py) as f32 / drop as f32).max(0.12)
            });
            c.fill(x, base + down_h, col, 1);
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
    c.set(tx - 2 * scale, ty - 2 * scale, tw + 4 * scale, th + 4 * scale, 0);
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
        assert!(c.a.chunks(40).all(|row| row[end as usize..].iter().all(|&v| v == 0)));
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

    #[test]
    fn rate_graph_fills_from_the_right() {
        let pts = vec![
            RatePoint {
                down: 1e6,
                up: 2e5,
            };
            10
        ];
        let mut c = Canvas::new(60, 30, 1);
        rate_graph(&mut c, 60, 30, &pts, 2, 0.7);
        let column = |x: usize| (0..30).filter(|y| c.a[y * 60 + x] == 255).count();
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
