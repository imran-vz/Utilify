//! The menu-bar strip: temperature and fan speed with a level bar under
//! each, then the network speed over how full the startup disk is.
//!
//! ```text
//!   49°   ▼ 7.6M
//!  ██░░░
//!  1454   ●  62%
//!  █░░░░
//! ```
//!
//! The network speed is download and upload added together. Its arrow and
//! colour say which of the two is larger: green and down for download,
//! yellow and up for upload. Everything else is in the menu bar's own ink.
//!
//! Drawn straight into a [`Canvas`] (no SVG, no image codec): a frame is a
//! few thousand pixel writes. [`StripRenderer::render`] says whether the
//! picture changed, so an unchanged strip costs the caller nothing.
//!
//! Sizes are in points. The strip is [`HEIGHT_PT`] tall and as wide as its
//! parts need ([`StripContent::width_pt`]); a part that's switched off takes
//! no room.

use crate::dither::Canvas;

/// The menu bar's thickness.
pub const HEIGHT_PT: u32 = 22;

/// Everything sits on the point grid, text included (its own 5×7 pixel
/// face), so the strip is the same picture at 1× and 2× and has no soft
/// edges at either.
///
/// Tops of the two text rows. Digits are [`GLYPH_H`] tall; a row's level
/// bar sits two points below them.
const ROW_TOP: [i32; 2] = [0, 11];
const GLYPH_H: i32 = 7;
const BAR_H: i32 = 1;

const AWAKE_W: i32 = 9;
/// Room for `5775` or `100°`.
const READOUT_W: i32 = 23;
/// The arrow, and the disk under it.
const MARK_W: i32 = 5;
/// Room for `120M` or `100%`.
const VALUE_W: i32 = 23;
const COLUMN_W: i32 = MARK_W + 1 + VALUE_W;
const GAP: i32 = 6;

/// Without level bars beside them, the speed and storage rows sit this much
/// lower, which centres them in the menu bar.
const NO_BARS_DROP: i32 = 2;
/// The top of the storage row when it has the menu bar to itself.
const ALONE_TOP: i32 = 8;

/// A disk with a hole in the middle, in the same format as [`glyph`].
const DISK: [u8; 5] = [0x0e, 0x1f, 0x1b, 0x1f, 0x0e];

/// The temperatures a full and an empty gauge stand for.
const COOL_C: f32 = 30.0;
const HOT_C: f32 = 100.0;

/// What the strip shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripContent {
    /// Current (download, upload) in bytes/s; `None` hides the speed.
    pub rates: Option<(f64, f64)>,
    /// Occupied fraction of the startup volume; `None` is a value not read
    /// yet (`--%`). Always shown, so the item never shrinks to nothing.
    pub disk_used: Option<f64>,
    /// A keep-awake session is running.
    pub awake: bool,
    /// The temperature readout: `None` hides it, `Some(None)` is a value
    /// not read yet (`--`).
    pub celsius: Option<Option<f32>>,
    /// The fan readout, and the fan's (min, max) rpm for its gauge.
    pub rpm: Option<Option<f32>>,
    pub rpm_range: Option<(f32, f32)>,
}

impl StripContent {
    fn readout(&self) -> bool {
        self.celsius.is_some() || self.rpm.is_some()
    }

    /// Width in points.
    pub fn width_pt(&self) -> u32 {
        let mut w = COLUMN_W;
        if self.readout() {
            w += READOUT_W + GAP;
        }
        if self.awake {
            w += AWAKE_W;
        }
        w as u32
    }
}

/// `54°`, or `--°` before the first reading.
pub fn temp_text(c: Option<f32>) -> String {
    match c {
        Some(c) => format!("{c:.0}°"),
        None => "--°".into(),
    }
}

/// `1445`, or `--` before the first reading.
pub fn rpm_text(rpm: Option<f32>) -> String {
    match rpm {
        Some(r) => format!("{r:.0}"),
        None => "--".into(),
    }
}

/// Up to this many bytes/s a rate reads `0`.
const IDLE: f64 = 500.0;

/// `18K`, `1.2M`, `120M`: at most four characters, so a rate stays in its
/// column.
pub fn rate_text(bytes_per_sec: f64) -> String {
    if bytes_per_sec <= IDLE {
        // `0K` reads as "OK".
        return "0".into();
    }
    crate::format::rate_compact(bytes_per_sec)
        .trim_start()
        .to_string()
}

/// `62%`, or `--%` before the first reading.
pub fn disk_text(used: Option<f64>) -> String {
    match used {
        Some(used) => format!("{:.0}%", (used.clamp(0.0, 1.0) * 100.0).round()),
        None => "--%".into(),
    }
}

/// The direction most of the traffic is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Down,
    Up,
}

impl Flow {
    /// `None` while there's too little traffic to put a number on.
    pub fn of(down: f64, up: f64) -> Option<Self> {
        if down + up <= IDLE {
            None
        } else if up > down {
            Some(Flow::Up)
        } else {
            Some(Flow::Down)
        }
    }

    /// Green for download, yellow for upload. Both are darker on a light
    /// menu bar, where the bright ones would be hard to read.
    pub fn color(self, dark: bool) -> [u8; 3] {
        match (self, dark) {
            (Flow::Down, true) => [48, 209, 88],
            (Flow::Down, false) => [18, 112, 44],
            (Flow::Up, true) => [255, 214, 10],
            (Flow::Up, false) => [148, 88, 0],
        }
    }
}

/// How full the temperature gauge is.
pub fn temp_level(c: f32) -> f32 {
    ((c - COOL_C) / (HOT_C - COOL_C)).clamp(0.0, 1.0)
}

/// How full the fan gauge is: where `rpm` sits between the fan's limits.
pub fn rpm_level(rpm: f32, range: Option<(f32, f32)>) -> f32 {
    match range {
        Some((min, max)) if max > min => ((rpm - min) / (max - min)).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// The strip's typeface: 7 rows per glyph, most significant bit leftmost,
/// in the low `width` bits of each row.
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
        'K' => (5, [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11]),
        'M' => (5, [0x11, 0x1b, 0x15, 0x15, 0x11, 0x11, 0x11]),
        'G' => (5, [0x0e, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0e]),
        'T' => (5, [0x1f, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04]),
        '-' => (4, [0x00, 0x00, 0x00, 0x0f, 0x00, 0x00, 0x00]),
        '%' => (5, [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03]),
        '.' => (1, [0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x01]),
        '°' => (3, [0x02, 0x05, 0x02, 0x00, 0x00, 0x00, 0x00]),
        _ => (3, [0; 7]),
    }
}

/// Width in points of `text` in the strip's face, a point between glyphs.
pub fn text_width(text: &str) -> i32 {
    let n = text.chars().count() as i32;
    text.chars().map(|c| glyph(c).0).sum::<i32>() + (n - 1).max(0)
}

/// A drawn strip: one ink, but for the part of it in a colour.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub canvas: Canvas,
    pub tint: Option<Tint>,
}

/// A rectangle of the canvas, in pixels, whose ink takes the flow's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tint {
    pub flow: Flow,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Picture {
    /// Premultiplied RGBA for a dark menu bar (white ink) or a light one
    /// (black ink).
    pub fn to_rgba(&self, dark: bool, opacity: u8, out: &mut Vec<u8>) {
        let ink = if dark { [255; 3] } else { [0; 3] };
        self.canvas.to_rgba(ink, opacity, true, out);
        let Some(t) = self.tint else { return };
        let color = t.flow.color(dark);
        let pixels = out.as_chunks_mut::<4>().0;
        for row in pixels
            .chunks_exact_mut(self.canvas.width as usize)
            .skip(t.y as usize)
            .take(t.h as usize)
        {
            for px in &mut row[t.x as usize..(t.x + t.w) as usize] {
                let a = px[3] as u32;
                for (v, c) in px.iter_mut().zip(color) {
                    *v = (c as u32 * a / 255) as u8;
                }
            }
        }
    }
}

/// Draws strips. Keeps the last picture's buffer, so drawing doesn't
/// allocate.
#[derive(Default)]
pub struct StripRenderer {
    scratch: Canvas,
}

impl StripRenderer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Draw `content` at `scale` pixels per point into `out`. Returns
    /// whether `out` changed.
    pub fn render(&mut self, content: &StripContent, scale: u32, out: &mut Picture) -> bool {
        let scale = scale.max(1);
        let mut c = std::mem::take(&mut self.scratch);
        c.reset(content.width_pt() * scale, HEIGHT_PT * scale, scale);
        let tint = draw(content, scale as i32, &mut c);
        let changed = c != out.canvas || tint != out.tint;
        if changed {
            std::mem::swap(&mut c, &mut out.canvas);
            out.tint = tint;
        }
        self.scratch = c;
        changed
    }
}

/// Returns the part to colour, if any.
fn draw(content: &StripContent, u: i32, c: &mut Canvas) -> Option<Tint> {
    let mut x = 0;

    if content.awake {
        // A capsule standing upright: solid top, dotted bottom.
        c.fill((x + 1) * u, 4 * u, 3 * u, u);
        c.fill(x * u, 5 * u, 5 * u, 6 * u);
        c.shade(x * u, 11 * u, 5 * u, 6 * u, 0.5);
        c.shade((x + 1) * u, 17 * u, 3 * u, u, 0.5);
        x += AWAKE_W;
    }

    if content.readout() {
        let rows = [
            content.celsius.map(|v| (temp_text(v), v.map(temp_level))),
            content
                .rpm
                .map(|v| (rpm_text(v), v.map(|r| rpm_level(r, content.rpm_range)))),
        ];
        // Each readout keeps its row, so text doesn't jump when the other
        // is switched off.
        for (row, item) in rows.into_iter().enumerate() {
            let Some((text, level)) = item else { continue };
            text_right(c, &text, x + READOUT_W, ROW_TOP[row], u);
            let filled = level.map_or(0, |l| (l * READOUT_W as f32).round() as i32);
            bar(
                c,
                x,
                ROW_TOP[row] + GLYPH_H + 2,
                READOUT_W,
                BAR_H,
                filled,
                u,
            );
        }
        x += READOUT_W + GAP;
    }

    // Beside the readouts the rows line up with theirs.
    let drop = if content.readout() { 0 } else { NO_BARS_DROP };
    let right = x + COLUMN_W;

    let mut tint = None;
    if let Some((down, up)) = content.rates {
        let top = ROW_TOP[0] + drop;
        text_right(c, &rate_text(down + up), right, top, u);
        if let Some(flow) = Flow::of(down, up) {
            arrow(c, x, top + 2, u, flow == Flow::Down);
            tint = Some(Tint {
                flow,
                x: (x * u) as u32,
                y: (top * u) as u32,
                w: (COLUMN_W * u) as u32,
                h: (GLYPH_H * u) as u32,
            });
        }
    }

    let top = if content.rates.is_none() && !content.readout() {
        ALONE_TOP
    } else {
        ROW_TOP[1] + drop
    };
    bitmap(c, x, top + 1, MARK_W, &DISK, u);
    text_right(c, &disk_text(content.disk_used), right, top, u);
    tint
}

/// Text ending at point `right`, its top at point `top`.
fn text_right(c: &mut Canvas, text: &str, right: i32, top: i32, u: i32) {
    let mut x = right - text_width(text);
    for ch in text.chars() {
        let (w, rows) = glyph(ch);
        bitmap(c, x, top, w, &rows, u);
        x += w + 1;
    }
}

/// Rows of `w` points from point (`x`, `y`), as [`glyph`] gives them.
fn bitmap(c: &mut Canvas, x: i32, y: i32, w: i32, rows: &[u8], u: i32) {
    for (row, bits) in rows.iter().enumerate() {
        for col in 0..w {
            if bits >> (w - 1 - col) & 1 == 1 {
                c.fill((x + col) * u, (y + row as i32) * u, u, u);
            }
        }
    }
}

/// A level bar from point (`x`, `y`), `w` points long: solid for the first
/// `filled` points, dots for the rest.
fn bar(c: &mut Canvas, x: i32, y: i32, w: i32, h: i32, filled: i32, u: i32) {
    for col in 0..w {
        // Every other point, whatever the bar's position on the grid.
        if col % 2 == 0 {
            c.fill((x + col) * u, y * u, u, h * u);
        }
    }
    c.fill(x * u, y * u, filled.clamp(0, w) * u, h * u);
}

/// A small triangle with its top at point `y`, pointing down for received
/// and up for sent.
fn arrow(c: &mut Canvas, x: i32, y: i32, u: i32, down: bool) {
    for row in 0..3 {
        let inset = if down { row } else { 2 - row };
        c.fill((x + inset) * u, (y + row) * u, (5 - 2 * inset) * u, u);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> StripContent {
        StripContent {
            rates: Some((7.6e6, 21e3)),
            disk_used: Some(0.6),
            awake: true,
            celsius: Some(Some(54.0)),
            rpm: Some(Some(1445.0)),
            rpm_range: Some((1200.0, 5800.0)),
        }
    }

    #[test]
    fn parts_take_room_only_when_shown() {
        let bare = StripContent::default();
        // Storage always shows, so there's always something to click.
        assert_eq!(bare.width_pt(), COLUMN_W as u32);
        // The speed sits over it and needs no more room.
        let rates = StripContent {
            rates: Some((0.0, 0.0)),
            ..Default::default()
        };
        assert_eq!(rates.width_pt(), bare.width_pt());
        assert!(full().width_pt() > rates.width_pt());
        // Either readout alone takes the same room as both.
        let temp = StripContent {
            celsius: Some(None),
            ..Default::default()
        };
        let both = StripContent {
            celsius: Some(None),
            rpm: Some(None),
            ..Default::default()
        };
        assert_eq!(temp.width_pt(), both.width_pt());
    }

    #[test]
    fn the_flow_is_the_larger_direction() {
        assert_eq!(Flow::of(7.6e6, 21e3), Some(Flow::Down));
        assert_eq!(Flow::of(21e3, 7.6e6), Some(Flow::Up));
        assert_eq!(Flow::of(1e6, 1e6), Some(Flow::Down));
        // No colour on a number that reads 0, however it's split.
        assert_eq!(Flow::of(0.0, 0.0), None);
        assert_eq!(Flow::of(100.0, 400.0), None);
        assert_eq!(rate_text(500.0), "0");
        assert_eq!(Flow::of(301.0, 200.0), Some(Flow::Down));
        assert_eq!(rate_text(501.0), "1K");
    }

    #[test]
    fn readouts_and_rates_are_short() {
        assert_eq!(temp_text(Some(53.6)), "54°");
        assert_eq!(temp_text(None), "--°");
        assert_eq!(rpm_text(Some(1444.6)), "1445");
        assert_eq!(rate_text(21_000.0), "21K");
        assert_eq!(rate_text(7_600_000.0), "7.6M");
        assert_eq!(rate_text(0.0), "0");
        assert_eq!(rate_text(499.0), "0");
        assert_eq!(rate_text(120_000_000.0), "120M");
        // The widest texts fit their columns.
        assert!(text_width("5775") <= READOUT_W && text_width("100°") <= READOUT_W);
        assert!(text_width("120M") <= VALUE_W && text_width("9.9M") <= VALUE_W);
        assert_eq!(disk_text(Some(0.534)), "53%");
        assert_eq!(disk_text(Some(1.2)), "100%");
        assert_eq!(disk_text(None), "--%");
        assert!(text_width("100%") <= VALUE_W && text_width("--%") <= VALUE_W);
        assert_eq!(temp_level(30.0), 0.0);
        assert_eq!(temp_level(65.0), 0.5);
        assert_eq!(temp_level(140.0), 1.0);
        assert_eq!(rpm_level(3500.0, Some((1200.0, 5800.0))), 0.5);
        assert_eq!(rpm_level(3500.0, None), 0.0);
    }

    #[test]
    fn renders_at_both_scales_and_reports_changes() {
        let mut r = StripRenderer::new();
        let content = full();
        let mut one = Picture::default();
        assert!(r.render(&content, 1, &mut one));
        assert_eq!(
            (one.canvas.width, one.canvas.height),
            (content.width_pt(), HEIGHT_PT)
        );
        assert!(
            !r.render(&content, 1, &mut one),
            "same content, same picture"
        );
        let mut two = Picture::default();
        assert!(r.render(&content, 2, &mut two));
        assert_eq!(
            (two.canvas.width, two.canvas.height),
            (one.canvas.width * 2, one.canvas.height * 2)
        );
        let ink = |p: &Picture| p.canvas.a.iter().filter(|&&v| v == 255).count();
        assert_eq!(ink(&two), ink(&one) * 4, "2x is 1x with doubled pixels");

        let mut other = content.clone();
        other.disk_used = Some(0.9);
        assert!(r.render(&other, 1, &mut one));
    }

    #[test]
    fn only_the_speed_is_coloured() {
        let mut r = StripRenderer::new();
        // The colours in the picture, and the rows the tinted ones are on.
        let mut look = |rates, dark| {
            let mut p = Picture::default();
            r.render(&StripContent { rates, ..full() }, 2, &mut p);
            let mut rgba = Vec::new();
            p.to_rgba(dark, 255, &mut rgba);
            let plain = if dark { [255; 3] } else { [0; 3] };
            let mut tinted = Vec::new();
            for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
                let [cr, cg, cb, a] = *px;
                if a > 0 && [cr, cg, cb] != plain {
                    tinted.push(([cr, cg, cb], i as i32 / p.canvas.width as i32));
                }
            }
            tinted
        };
        for dark in [true, false] {
            for (rates, flow) in [((7.6e6, 21e3), Flow::Down), ((21e3, 7.6e6), Flow::Up)] {
                let tinted = look(Some(rates), dark);
                assert!(!tinted.is_empty());
                for (color, row) in tinted {
                    assert_eq!(color, flow.color(dark));
                    assert!(row < GLYPH_H * 2, "storage keeps the plain ink");
                }
            }
            assert!(look(Some((0.0, 0.0)), dark).is_empty());
            assert!(look(None, dark).is_empty());
        }
    }
}
