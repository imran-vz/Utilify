//! One-bit textures: the ordered-dither shades, ramps and pixel glyphs that
//! give the workbench its look, shared with the menu-bar app through
//! `utilify_core::dither`.
//!
//! Every texture is an alpha mask (white where inked), built once and tinted
//! where it's drawn, so the same bitmaps serve both appearances. They are
//! shown with nearest filtering at a whole number of points per cell, which
//! keeps the pattern crisp at 1× and 2×.

use crate::engine::STRIP_COLS;
use rune::{Color, El, ImageFilter, Pixels, PixelsWrap, el};
use std::cell::RefCell;
use std::collections::HashMap;
use utilify_core::dither::inked;

/// Points per dither cell.
pub const CELL: f32 = 2.0;
/// Shades in the tile set: 0 (clear) to `LEVELS` (solid).
const LEVELS: usize = 16;
/// Cells in the ramp bitmap.
const RAMP_W: u32 = 256;
const RAMP_H: u32 = 64;
/// Rows of cells in a stage's entropy strip.
pub const STRIP_ROWS: u32 = 5;

/// A small picture on a pixel grid: `#` is ink.
pub type Art = &'static [&'static str];

pub struct Tex {
    /// Glyph masks, built on first use and kept: a new `Pixels` every view
    /// would upload a new texture every frame.
    glyphs: RefCell<HashMap<usize, Pixels>>,
    tiles: Vec<Pixels>,
    /// Solid at the left, clear at the right.
    ramp: Pixels,
}

impl Tex {
    pub fn new() -> Tex {
        let tiles = (0..=LEVELS)
            .map(|l| mask(8, 8, |x, y| inked(x, y, l as f32 / LEVELS as f32)))
            .collect();
        let ramp = mask(RAMP_W, RAMP_H, |x, y| {
            // Ease the fade so the dense end holds longer.
            let t = 1.0 - x as f32 / (RAMP_W - 1) as f32;
            inked(x, y, t * t)
        });
        Tex {
            glyphs: RefCell::default(),
            tiles,
            ramp,
        }
    }

    /// An element filled with an even shade (`level` 0..=1) of `color`.
    pub fn shade(&self, level: f32, color: Color) -> El {
        let i = (level.clamp(0.0, 1.0) * LEVELS as f32).round() as usize;
        el().pixels_tile(&self.tiles[i], [8.0 * CELL, 8.0 * CELL])
            .pixels_tint(color)
            .image_filter(ImageFilter::Nearest)
    }

    /// An element whose shade fades from solid at its left edge to clear
    /// `span` points to the right.
    pub fn ramp(&self, span: f32, color: Color) -> El {
        let h = RAMP_H as f32 * span / RAMP_W as f32;
        // Whole cells: the ramp's cell size is span / RAMP_W points.
        el().pixels_wrap(&self.ramp, [0.0, 0.0, span, h], PixelsWrap::Repeat)
            .pixels_tint(color)
            .image_filter(ImageFilter::Nearest)
    }
}

/// Width of the ramp that keeps its cells at [`CELL`] points.
pub const RAMP_SPAN: f32 = RAMP_W as f32 * CELL;

/// An alpha mask from a predicate over its cells.
fn mask(w: u32, h: u32, on: impl Fn(u32, u32) -> bool) -> Pixels {
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let a = if on(x, y) { 255 } else { 0 };
            rgba.extend_from_slice(&[255, 255, 255, a]);
        }
    }
    Pixels::from_rgba(w, h, rgba)
}

/// A stage's entropy strip: one column of cells per window of its data,
/// each shaded by that window's entropy (0..=64), so the strip's length
/// shows the size and its texture the kind of data.
pub fn strip(levels: &[u8]) -> Pixels {
    let cols = levels.len().min(STRIP_COLS) as u32;
    mask(STRIP_COLS as u32, STRIP_ROWS, |x, y| {
        x < cols && inked(x, y, levels[x as usize] as f32 / 64.0)
    })
}

/// A bar chart as a mask: one column per value (0..=1), `rows` cells tall,
/// each bar dithered denser toward its foot.
pub fn bars(values: &[f32], rows: u32) -> Pixels {
    mask(values.len() as u32, rows, |x, y| {
        let top = rows as f32 * (1.0 - values[x as usize].clamp(0.0, 1.0));
        let y = y as f32;
        // Any byte that occurs at all gets its bottom cell.
        (y >= top || (values[x as usize] > 0.0 && y >= rows as f32 - 1.0))
            && inked(x, y as u32, 0.45 + 0.55 * (y / rows as f32))
    })
}

/// Size of a strip element, in points.
pub const STRIP_W: f32 = STRIP_COLS as f32 * CELL;
pub const STRIP_H: f32 = STRIP_ROWS as f32 * CELL;

/// The strip as an element.
pub fn strip_el(pixels: &Pixels, color: Color) -> El {
    el().size(STRIP_W, STRIP_H)
        .pixels(pixels)
        .pixels_tint(color)
        .image_filter(ImageFilter::Nearest)
}

impl Tex {
    /// A pixel glyph drawn at `cell` points per pixel.
    pub fn glyph(&self, art: Art, cell: f32, color: Color) -> El {
        let h = art.len() as u32;
        let w = art.first().map_or(0, |r| r.len()) as u32;
        let px = self
            .glyphs
            .borrow_mut()
            .entry(art.as_ptr() as usize)
            .or_insert_with(|| {
                let rows: Vec<&[u8]> = art.iter().map(|r| r.as_bytes()).collect();
                mask(w, h, |x, y| rows[y as usize].get(x as usize) == Some(&b'#'))
            })
            .clone();
        let (pw, ph) = (w as f32 * cell, h as f32 * cell);
        let art = el()
            .size(pw, ph)
            .pixels(&px)
            .pixels_tint(color)
            .image_filter(ImageFilter::Nearest);
        // An odd-sized glyph centred in an even-sized box would sit on a
        // half pixel at 1× and smear, so it goes in an even-sized frame.
        let even = |v: f32| v + v % 2.0;
        if even(pw) == pw && even(ph) == ph {
            art
        } else {
            el().size(even(pw), even(ph)).child(art)
        }
    }
}

/// Glyphs. The rail's are 13 pixels square, the controls' 9.
pub mod art {
    use super::Art;

    /// A signal chain: three stages on a line.
    pub const PIPELINE: Art = &[
        "#####........",
        "#####........",
        "#####........",
        "..#..........",
        "..#..........",
        "..#######....",
        "....#####....",
        "....#####....",
        "......#......",
        "......#......",
        "......#######",
        "........#####",
        "........#####",
    ];
    /// A byte grid under a lens.
    pub const INSPECT: Art = &[
        "##.##.##.##..",
        "##.##.##.##..",
        ".............",
        "##.##.##.##..",
        "##.##.##.##..",
        ".............",
        "##.##..####..",
        "##.##.#....#.",
        "......#....#.",
        "##.##.#....#.",
        "##.##..####..",
        "...........##",
        "............#",
    ];
    pub const CLOSE: Art = &[
        ".........",
        ".#.....#.",
        "..#...#..",
        "...#.#...",
        "....#....",
        "...#.#...",
        "..#...#..",
        ".#.....#.",
        ".........",
    ];
    pub const UP: Art = &[
        ".........",
        "....#....",
        "...###...",
        "..#.#.#..",
        ".#..#..#.",
        "....#....",
        "....#....",
        "....#....",
        ".........",
    ];
    pub const DOWN: Art = &[
        ".........",
        "....#....",
        "....#....",
        "....#....",
        ".#..#..#.",
        "..#.#.#..",
        "...###...",
        "....#....",
        ".........",
    ];
    pub const PLUS: Art = &[
        ".........",
        "....#....",
        "....#....",
        "....#....",
        ".#######.",
        "....#....",
        "....#....",
        "....#....",
        ".........",
    ];
    /// On / off.
    pub const POWER: Art = &[
        "....#....",
        "..#.#.#..",
        ".#..#..#.",
        "#...#...#",
        "#.......#",
        "#.......#",
        ".#.....#.",
        "..#...#..",
        "...###...",
    ];
    /// A breakpoint.
    pub const DOT: Art = &[
        ".........",
        "...###...",
        "..#####..",
        ".#######.",
        ".#######.",
        ".#######.",
        "..#####..",
        "...###...",
        ".........",
    ];
    pub const RING: Art = &[
        ".........",
        "...###...",
        "..#...#..",
        ".#.....#.",
        ".#.....#.",
        ".#.....#.",
        "..#...#..",
        "...###...",
        ".........",
    ];
    pub const STAR: Art = &[
        "....#....",
        "....#....",
        "...###...",
        "#########",
        ".#######.",
        "..#####..",
        "..#####..",
        ".##...##.",
        ".#.....#.",
    ];
    pub const CHEVRON: Art = &[
        ".........",
        ".........",
        ".#.....#.",
        "..#...#..",
        "...#.#...",
        "....#....",
        ".........",
        ".........",
        ".........",
    ];
    pub const CHECK: Art = &[
        ".........",
        ".......#.",
        "......#..",
        ".....#...",
        ".#..#....",
        "..##.....",
        "...#.....",
        ".........",
        ".........",
    ];
    /// Return: the key that confirms.
    pub const RETURN: Art = &[
        ".........",
        ".......#.",
        ".......#.",
        "..#....#.",
        ".##....#.",
        "########.",
        ".##......",
        "..#......",
        ".........",
    ];
}
