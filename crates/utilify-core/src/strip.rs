//! The menu-bar strip: temperature and fan speed with a level bar under
//! each, the two rates, and a dithered graph of recent traffic over the
//! storage bar.
//!
//! ```text
//!   49°   ▼ 7.6M
//!  ██░░░             ▂▄▆█▆▄   recent download
//!  1454   ▲  21K  ▂▄▆██████
//!  █░░░░          ██████░░░   storage
//! ```
//!
//! Every bar reads the same way: solid is the value, dots are the rest.
//!
//! Drawn straight into a [`Canvas`] (no SVG, no image codec): a frame is a
//! few thousand pixel writes. [`StripRenderer::render`] says whether the
//! picture changed, so an unchanged strip costs the caller nothing.
//!
//! Sizes are in points. The strip is [`HEIGHT_PT`] tall and as wide as its
//! parts need ([`StripContent::width_pt`]); a part that's switched off takes
//! no room.

use crate::dither::Canvas;
use crate::history::RatePoint;

/// The menu bar's thickness.
pub const HEIGHT_PT: u32 = 22;
/// Samples in the graph, one point wide each.
pub const SLOTS: usize = 40;
/// Below this peak the graph stays low, so idle chatter (a few KB/s)
/// doesn't fill it.
pub const MIN_PEAK: f64 = 16_000.0;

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
const ARROW_W: i32 = 5;
/// Room for `120M`.
const RATE_W: i32 = 23;
const GAP: i32 = 6;

/// The graph rises from `GRAPH_LINE` to at most `GRAPH_TOP`.
const GRAPH_TOP: i32 = 1;
const GRAPH_LINE: i32 = 17;
const DISK_TOP: i32 = 19;
const DISK_H: i32 = 2;

/// The temperatures a full and an empty gauge stand for.
const COOL_C: f32 = 30.0;
const HOT_C: f32 = 100.0;

/// What the strip shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StripContent {
    /// Recent rates, oldest first; the newest [`SLOTS`] are drawn.
    pub points: Vec<RatePoint>,
    /// Current (download, upload) in bytes/s; `None` hides the rates.
    pub rates: Option<(f64, f64)>,
    /// Occupied fraction of the startup volume; `None` hides the bar.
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
        let mut w = SLOTS as i32;
        if self.rates.is_some() {
            w += ARROW_W + 1 + RATE_W + GAP;
        }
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

/// `18K`, `1.2M`, `120M`: at most four characters, so the rates stay in
/// their column.
pub fn rate_text(bytes_per_sec: f64) -> String {
    if bytes_per_sec < 500.0 {
        // `0K` reads as "OK".
        return "0".into();
    }
    crate::format::rate_compact(bytes_per_sec)
        .trim_start()
        .to_string()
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

/// Heights (0..=1) of the newest [`SLOTS`] download samples, oldest
/// first, scaled to their peak (at least `min_peak`). Slots not yet sampled
/// are `None`, so a fresh graph fills in from the right.
pub fn columns(points: &[RatePoint], min_peak: f64) -> Vec<Option<f32>> {
    let pts = &points[points.len().saturating_sub(SLOTS)..];
    let peak = pts.iter().fold(min_peak, |m, p| m.max(p.down));
    let mut out = vec![None; SLOTS - pts.len()];
    out.extend(
        pts.iter()
            .map(|p| Some((p.down / peak).clamp(0.0, 1.0) as f32)),
    );
    out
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
    pub fn render(&mut self, content: &StripContent, scale: u32, out: &mut Canvas) -> bool {
        let scale = scale.max(1);
        let mut c = std::mem::take(&mut self.scratch);
        c.reset(content.width_pt() * scale, HEIGHT_PT * scale, scale);
        draw(content, scale as i32, &mut c);
        let changed = c != *out;
        if changed {
            std::mem::swap(&mut c, out);
        }
        self.scratch = c;
        changed
    }
}

fn draw(content: &StripContent, u: i32, c: &mut Canvas) {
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
            bar(c, x, ROW_TOP[row] + GLYPH_H + 2, READOUT_W, BAR_H, filled, u);
        }
        x += READOUT_W + GAP;
    }

    if let Some((down, up)) = content.rates {
        let right = x + ARROW_W + 1 + RATE_W;
        for (row, v, is_down) in [(0, down, true), (1, up, false)] {
            arrow(c, x, ROW_TOP[row] + 2, u, is_down);
            text_right(c, &rate_text(v), right, ROW_TOP[row], u);
        }
        x = right + GAP;
    }

    graph(c, &columns(&content.points, MIN_PEAK), x, u);
    if let Some(used) = content.disk_used {
        let used = (used.clamp(0.0, 1.0) * SLOTS as f64).round() as i32;
        bar(c, x, DISK_TOP, SLOTS as i32, DISK_H, used, u);
    }
}

/// Text ending at point `right`, its top at point `top`.
fn text_right(c: &mut Canvas, text: &str, right: i32, top: i32, u: i32) {
    let mut x = right - text_width(text);
    for ch in text.chars() {
        let (w, rows) = glyph(ch);
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..w {
                if bits >> (w - 1 - col) & 1 == 1 {
                    c.fill((x + col) * u, (top + row as i32) * u, u, u);
                }
            }
        }
        x += w + 1;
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

/// The traffic graph from point `x`: an area rising from the line, a solid
/// outline over dots that thin towards the line.
fn graph(c: &mut Canvas, columns: &[Option<f32>], x: i32, u: i32) {
    let full = GRAPH_LINE - GRAPH_TOP;
    let mut last: Option<i32> = None;
    for (i, col) in columns.iter().enumerate() {
        let cx = (x + i as i32) * u;
        let Some(down) = *col else {
            // Not sampled yet: a dotted line, so the graph reads as a graph.
            if i % 2 == 0 {
                c.fill(cx, (GRAPH_LINE - 1) * u, u, u);
            }
            last = None;
            continue;
        };
        let h = ((down * full as f32).round() as i32).max(1);
        c.shade_with(cx, (GRAPH_LINE - h) * u, u, h * u, |_, py| {
            let above = h - py / u;
            0.3 + 0.45 * above as f32 / full as f32
        });
        // The outline: this column's top, joined to the last column's.
        let from = last.map_or(h, |l| l.max(h));
        let run = last.map_or(1, |l| (l - h).abs().max(1));
        c.fill(cx, (GRAPH_LINE - from) * u, u, run * u);
        last = Some(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(down: f64, up: f64) -> RatePoint {
        RatePoint { down, up }
    }

    fn full() -> StripContent {
        StripContent {
            points: (0..60).map(|i| p(i as f64 * 1e5, 2e5)).collect(),
            rates: Some((7.6e6, 21e3)),
            disk_used: Some(0.6),
            awake: true,
            celsius: Some(Some(54.0)),
            rpm: Some(Some(1445.0)),
            rpm_range: Some((1200.0, 5800.0)),
        }
    }

    #[test]
    fn columns_are_right_aligned_and_share_a_peak() {
        let c = columns(&[p(50.0, 0.0), p(100.0, 900.0)], 1.0);
        assert_eq!(c.len(), SLOTS);
        assert!(c[..SLOTS - 2].iter().all(Option::is_none));
        // Upload doesn't count towards the scale.
        assert_eq!(c[SLOTS - 2], Some(0.5));
        assert_eq!(c[SLOTS - 1], Some(1.0));
        // Quiet traffic stays low.
        let quiet = columns(&[p(1_600.0, 0.0)], MIN_PEAK);
        assert_eq!(quiet[SLOTS - 1], Some(0.1));
        // Only the newest SLOTS count.
        let many: Vec<_> = (0..SLOTS + 5).map(|i| p(i as f64, 0.0)).collect();
        assert!(columns(&many, 1.0).iter().all(Option::is_some));
    }

    #[test]
    fn parts_take_room_only_when_shown() {
        let bare = StripContent::default();
        assert_eq!(bare.width_pt(), SLOTS as u32);
        let rates = StripContent {
            rates: Some((0.0, 0.0)),
            ..Default::default()
        };
        assert!(rates.width_pt() > bare.width_pt());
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
        assert!(text_width("120M") <= RATE_W && text_width("9.9M") <= RATE_W);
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
        let mut one = Canvas::default();
        assert!(r.render(&content, 1, &mut one));
        assert_eq!((one.width, one.height), (content.width_pt(), HEIGHT_PT));
        assert!(!r.render(&content, 1, &mut one), "same content, same picture");
        let mut two = Canvas::default();
        assert!(r.render(&content, 2, &mut two));
        assert_eq!((two.width, two.height), (one.width * 2, one.height * 2));
        let ink = |c: &Canvas| c.a.iter().filter(|&&v| v == 255).count();
        assert_eq!(ink(&two), ink(&one) * 4, "2x is 1x with doubled pixels");

        let mut other = content.clone();
        other.disk_used = Some(0.9);
        assert!(r.render(&other, 1, &mut one));
    }

    #[test]
    fn the_storage_bar_fills_with_use() {
        let mut r = StripRenderer::new();
        let mut bar = |used: f64| {
            let mut c = Canvas::default();
            r.render(
                &StripContent {
                    disk_used: Some(used),
                    ..Default::default()
                },
                1,
                &mut c,
            );
            let row = DISK_TOP as usize * c.width as usize;
            c.a[row..row + c.width as usize]
                .iter()
                .take_while(|&&v| v == 255)
                .count()
        };
        assert!(bar(0.5) >= SLOTS / 2);
        assert_eq!(bar(1.0), SLOTS);
    }
}
