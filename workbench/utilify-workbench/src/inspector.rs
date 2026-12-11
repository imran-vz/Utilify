//! The data view: one stage's data as text or as a hex dump, with its
//! numbers above it. Any tool can show one.
//!
//! Data is laid out as fixed-height rows wrapped to the view's width in
//! characters, and only the rows on screen are built, so a megabyte scrolls
//! like a line. At most [`MAX_SHOWN`] bytes are laid out; copying and saving
//! take everything.

use crate::app::App;
use crate::engine::Summary;
use crate::theme::{self, MONO_ADVANCE, ROW_H};
use crate::widgets::{self, Ui, caps, thousands};
use rune::{El, GrowthSpec, ScrollSpec, Tx, col, el, row, spacer, text};
use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use utilify_chef::Dish;

/// The view lays out at most this much; Copy and Save take all of it.
pub const MAX_SHOWN: usize = 1024 * 1024;
/// And at most this many rows (a megabyte of newlines is a million).
const MAX_ROWS: usize = 200_000;
/// Width of the line-number / offset gutter, in characters.
const GUTTER: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Text,
    Hex,
}

/// One row of the text view: a byte range of the shown text, and the line
/// number when it starts a line (0 on a wrapped continuation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub start: u32,
    pub end: u32,
    pub line: u32,
}

/// The rows of one subject at one width, kept until either changes.
struct Laid {
    key: (usize, Mode, usize),
    /// Keeps the address in `key` from being reused.
    _dish: Arc<Dish>,
    /// Text mode: the shown text and its rows.
    text: String,
    rows: Vec<Row>,
    /// Hex mode: the shown bytes and how many go on a row.
    bytes: Vec<u8>,
    per_row: usize,
    /// The data continues past what is shown.
    cut: bool,
}

impl Laid {
    fn count(&self) -> usize {
        match self.key.1 {
            Mode::Text => self.rows.len(),
            Mode::Hex => self.bytes.len().div_ceil(self.per_row),
        }
    }
}

/// A data view's state: its mode and the laid-out rows of what it last
/// showed.
pub struct Viewer {
    pub mode: Mode,
    laid: RefCell<Option<Rc<Laid>>>,
}

impl Default for Viewer {
    fn default() -> Self {
        Viewer {
            mode: Mode::Text,
            laid: RefCell::new(None),
        }
    }
}

impl Viewer {
    /// Forget the laid-out rows (the app is at rest or the data is gone).
    pub fn release(&self) {
        *self.laid.borrow_mut() = None;
    }

    fn laid(&self, dish: &Arc<Dish>, mode: Mode, cols: usize) -> Rc<Laid> {
        let key = (Arc::as_ptr(dish) as usize, mode, cols);
        if let Some(l) = self.laid.borrow().as_ref()
            && l.key == key
        {
            return l.clone();
        }
        let laid = Rc::new(lay_out(dish, key));
        *self.laid.borrow_mut() = Some(laid.clone());
        laid
    }
}

fn lay_out(dish: &Arc<Dish>, key: (usize, Mode, usize)) -> Laid {
    let (_, mode, cols) = key;
    let mut laid = Laid {
        key,
        _dish: dish.clone(),
        text: String::new(),
        rows: vec![],
        bytes: vec![],
        per_row: 8,
        cut: false,
    };
    match mode {
        Mode::Text => {
            let full = dish.text();
            let mut end = full.len().min(MAX_SHOWN);
            while !full.is_char_boundary(end) {
                end -= 1;
            }
            laid.cut = end < full.len();
            laid.text = full[..end].to_string();
            laid.rows = wrap_rows(&laid.text, cols.saturating_sub(GUTTER + 1).max(8));
            if laid.rows.len() > MAX_ROWS {
                laid.rows.truncate(MAX_ROWS);
                laid.cut = true;
            }
        }
        Mode::Hex => {
            let full = dish.bytes();
            let end = full.len().min(MAX_SHOWN);
            laid.cut = end < full.len();
            laid.bytes = full[..end].to_vec();
            laid.per_row = hex_per_row(cols);
        }
    }
    laid
}

/// Bytes per hex row that fit `cols` characters: offset, the bytes in
/// groups of eight, and their text.
pub fn hex_per_row(cols: usize) -> usize {
    [32, 24, 16, 8]
        .into_iter()
        .find(|&n| hex_width(n) <= cols)
        .unwrap_or(8)
}

/// Characters a hex row of `n` bytes takes: `00000000  xx xx …  |text|`.
fn hex_width(n: usize) -> usize {
    8 + 2 + n * 3 + (n / 8 - 1) + 1 + n
}

/// Cut `text` into rows at most `cols` characters wide, breaking at every
/// newline. Wide characters count as two.
pub fn wrap_rows(text: &str, cols: usize) -> Vec<Row> {
    let cols = cols.max(1);
    let mut rows = Vec::new();
    let mut line = 1u32;
    let mut start = 0usize;
    let mut width = 0usize;
    let mut first = true;
    let mut push = |start: usize, end: usize, first: bool, line: u32| {
        // A carriage return before the newline isn't shown.
        let end = if end > start && text.as_bytes()[end - 1] == b'\r' {
            end - 1
        } else {
            end
        };
        rows.push(Row {
            start: start as u32,
            end: end as u32,
            line: if first { line } else { 0 },
        });
    };
    for (i, c) in text.char_indices() {
        if c == '\n' {
            push(start, i, first, line);
            line += 1;
            start = i + 1;
            width = 0;
            first = true;
            continue;
        }
        let w = char_width(c);
        if width + w > cols && i > start {
            push(start, i, first, line);
            start = i;
            width = 0;
            first = false;
        }
        width += w;
    }
    if start < text.len() {
        push(start, text.len(), first, line);
    }
    rows
}

/// Columns a character takes in a fixed-pitch face.
fn char_width(c: char) -> usize {
    match c as u32 {
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// One hex row: offset, bytes in groups of eight, then the bytes as text.
pub fn hex_row(bytes: &[u8], row: usize, per_row: usize) -> (String, String, String) {
    let start = row * per_row;
    let chunk = &bytes[start.min(bytes.len())..(start + per_row).min(bytes.len())];
    let mut hex = String::with_capacity(per_row * 3 + per_row / 8);
    for i in 0..per_row {
        if i > 0 {
            hex.push(' ');
            if i % 8 == 0 {
                hex.push(' ');
            }
        }
        match chunk.get(i) {
            Some(b) => hex.push_str(&format!("{b:02x}")),
            None => hex.push_str("  "),
        }
    }
    let ascii = chunk
        .iter()
        .map(|&b| {
            if (0x20..0x7f).contains(&b) {
                b as char
            } else {
                '·'
            }
        })
        .collect();
    (format!("{start:08x}"), hex, ascii)
}

/// What a view shows.
pub struct Subject<'a> {
    /// `OUTPUT`, `STEP 02`.
    pub tag: String,
    /// The operation's name, or what the stage is.
    pub title: String,
    pub dish: Option<&'a Arc<Dish>>,
    pub summary: Option<&'a Summary>,
    /// Shown in place of data: (is it an error, heading, detail).
    pub message: Option<(bool, String, String)>,
    pub took: Option<std::time::Duration>,
}

/// The view, `width` points wide. `lens` finds this view's state for the
/// mode switch; `actions` sit beside the switch.
pub fn view(
    ui: &Ui,
    viewer: &Viewer,
    subject: &Subject,
    width: f32,
    lens: fn(&mut App) -> &mut Viewer,
    actions: Vec<El>,
) -> El {
    let l = &ui.look;
    let pad = 16.0;
    let inner = (width - 2.0 * pad).max(120.0);

    let mut head = col().px(pad).pt(14.0).pb(12.0).gap(12.0).child(
        col().gap(2.0).child(caps(ui, &subject.tag)).child(
            text(subject.title.as_str())
                .font(theme::TITLE)
                .color(l.ink)
                .truncate(),
        ),
    );
    if let Some(s) = subject.summary {
        let mut stats = row()
            .flex_wrap()
            .gaps(10.0, 22.0)
            .child(widgets::stat(ui, "bytes", thousands(s.bytes)))
            .child(widgets::stat(ui, "chars", thousands(s.chars)))
            .child(widgets::stat(ui, "lines", thousands(s.lines)))
            .child(widgets::stat(ui, "type", s.kind.label()))
            .child(widgets::stat(ui, "entropy", format!("{:.2}", s.entropy)));
        if let Some(took) = subject.took {
            stats = stats.child(widgets::stat(ui, "time", widgets::duration(took)));
        }
        head = head.child(stats);
    }

    let mode = viewer.mode;
    let switch = row()
        .border(1.0, l.rule)
        .child(
            widgets::segment(ui, "view-text", "Text", mode == Mode::Text).on_press(
                move |s: &mut App, tx: &mut Tx| {
                    lens(s).mode = Mode::Text;
                    tx.instant();
                },
            ),
        )
        .child(
            widgets::segment(ui, "view-hex", "Hex", mode == Mode::Hex).on_press(
                move |s: &mut App, tx: &mut Tx| {
                    lens(s).mode = Mode::Hex;
                    tx.instant();
                },
            ),
        );
    let bar = row()
        .px(pad)
        .pb(12.0)
        .gap(8.0)
        .items_center()
        .child(switch)
        .child(spacer())
        .children(actions);

    let body = match (&subject.message, subject.dish) {
        (Some((error, heading, detail)), _) => message(ui, *error, heading, detail, pad),
        (None, Some(dish)) if !dish.is_empty() => {
            let cols = (inner / MONO_ADVANCE).floor() as usize;
            let laid = viewer.laid(dish, mode, cols);
            rows_view(ui, laid, pad)
        }
        _ => message(ui, false, "Nothing here", "This stage holds no data.", pad),
    };

    col()
        .key("data-view")
        .w(width)
        .h_full()
        .min_h(0.0)
        .fill(l.panel)
        .child(head)
        .child(bar)
        .child(el().h(1.0).w_full().fill(l.line))
        .child(body)
}

/// A heading and a line of detail, where data would be.
fn message(ui: &Ui, error: bool, heading: &str, detail: &str, pad: f32) -> El {
    let l = &ui.look;
    let ink = if error { l.accent } else { l.ink2 };
    col()
        .key("data-message")
        .grow(1.0)
        .min_h(0.0)
        .child(
            col()
                .padding(pad)
                .gap(6.0)
                .child(text(heading).font(theme::NAME).color(ink).wrap())
                .child(
                    text(detail)
                        .font(theme::MONO)
                        .color(if error { l.ink } else { l.ink3 })
                        .wrap()
                        .selectable(true),
                ),
        )
}

fn rows_view(ui: &Ui, laid: Rc<Laid>, pad: f32) -> El {
    let l = ui.look;
    let count = laid.count();
    let cut = laid.cut;
    let version = laid.key;
    let rows = laid.clone();
    let list = col()
        .key("rows")
        .w_full()
        .py(8.0)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            ROW_H,
            |_: &App, i| Cow::Owned(i.to_string()),
            move |_: &App, i| row_el(&rows, i, &l, pad),
        )
        .virtual_rows_version(version)
        .virtual_row_heights(|_: &App, _| ROW_H)
        .virtual_row_heights_version(version);
    let mut out = col().grow(1.0).min_h(0.0).child(
        col()
            // A new subject starts at the top.
            .key(format!("scroll-{:x}-{:?}", version.0, version.1))
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .selection_group(true)
            .child(list),
    );
    if cut {
        out = out.child(
            row()
                .px(pad)
                .h(28.0)
                .items_center()
                .border_sides([1.0, 0.0, 0.0, 0.0], l.line)
                .child(
                    text(format!(
                        "Showing the first {}. Copy and Save take all of it.",
                        utilify_core::format::bytes(MAX_SHOWN as u64)
                    ))
                    .font(theme::SMALL)
                    .color(l.ink2)
                    .truncate(),
                ),
        );
    }
    out
}

fn row_el(laid: &Laid, i: usize, l: &theme::Look, pad: f32) -> El {
    let gutter_w = GUTTER as f32 * MONO_ADVANCE;
    let base = row().h(ROW_H).px(pad).gap(MONO_ADVANCE).items_center();
    match laid.key.1 {
        Mode::Text => {
            let Some(r) = laid.rows.get(i) else {
                return base;
            };
            let shown: String = laid.text[r.start as usize..r.end as usize]
                .chars()
                .map(|c| match c {
                    '\t' => ' ',
                    c if c.is_control() => '·',
                    c => c,
                })
                .collect();
            let number = if r.line > 0 {
                r.line.to_string()
            } else {
                String::new()
            };
            base.child(
                text(number)
                    .font(theme::MONO)
                    .color(l.ink3)
                    .w(gutter_w)
                    .align(rune::Align::End)
                    .nowrap()
                    .a11y_hidden(),
            )
            .child(
                text(shown)
                    .font(theme::MONO)
                    .color(l.ink)
                    .nowrap()
                    .selectable(true),
            )
        }
        Mode::Hex => {
            let (offset, hex, ascii) = hex_row(&laid.bytes, i, laid.per_row);
            base.gap(2.0 * MONO_ADVANCE)
                .child(text(offset).font(theme::MONO).color(l.ink3).nowrap())
                .child(
                    text(hex)
                        .font(theme::MONO)
                        .color(l.ink)
                        .nowrap()
                        .selectable(true),
                )
                .child(
                    text(ascii)
                        .font(theme::MONO)
                        .color(l.ink2)
                        .nowrap()
                        .selectable(true),
                )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut(text: &str, cols: usize) -> Vec<(&str, u32)> {
        wrap_rows(text, cols)
            .into_iter()
            .map(|r| (&text[r.start as usize..r.end as usize], r.line))
            .collect()
    }

    #[test]
    fn rows_break_at_newlines_and_number_lines() {
        assert_eq!(cut("ab\ncd", 10), [("ab", 1), ("cd", 2)]);
        assert_eq!(cut("ab\n", 10), [("ab", 1)]);
        assert_eq!(cut("ab\n\ncd", 10), [("ab", 1), ("", 2), ("cd", 3)]);
        assert_eq!(cut("ab\r\ncd", 10), [("ab", 1), ("cd", 2)]);
        assert!(cut("", 10).is_empty());
    }

    #[test]
    fn long_lines_wrap_at_the_width() {
        assert_eq!(cut("abcdefgh", 3), [("abc", 1), ("def", 0), ("gh", 0)]);
        assert_eq!(cut("abcdef", 3), [("abc", 1), ("def", 0)]);
        // Wide characters take two columns and are never split.
        assert_eq!(cut("日本語x", 4), [("日本", 1), ("語x", 0)]);
        assert_eq!(cut("éé", 1), [("é", 1), ("é", 0)]);
    }

    #[test]
    fn every_byte_lands_in_exactly_one_row() {
        let text = "one two\nthree\n\nfour five six seven\n";
        for cols in 1..12 {
            let joined: String = wrap_rows(text, cols)
                .iter()
                .map(|r| &text[r.start as usize..r.end as usize])
                .collect();
            assert_eq!(joined, text.replace('\n', ""), "cols {cols}");
        }
    }

    #[test]
    fn hex_rows_group_by_eight_and_pad_the_last() {
        let bytes: Vec<u8> = (0x41..0x53).collect();
        let (offset, hex, ascii) = hex_row(&bytes, 0, 16);
        assert_eq!(offset, "00000000");
        assert_eq!(hex, "41 42 43 44 45 46 47 48  49 4a 4b 4c 4d 4e 4f 50");
        assert_eq!(ascii, "ABCDEFGHIJKLMNOP");
        let (offset, hex, ascii) = hex_row(&bytes, 1, 16);
        assert_eq!(offset, "00000010");
        assert_eq!(hex.trim_end(), "51 52");
        assert_eq!(hex.len(), 16 * 3, "padded so the text column lines up");
        assert_eq!(ascii, "QR");
        assert_eq!(hex_row(&[0, 0xff], 0, 8).2, "··");
    }

    #[test]
    fn hex_rows_fit_the_width() {
        assert_eq!(hex_width(8), 8 + 2 + 24 + 1 + 8);
        assert_eq!(hex_per_row(40), 8);
        assert_eq!(hex_per_row(hex_width(16)), 16);
        assert_eq!(hex_per_row(hex_width(16) - 1), 8);
        assert_eq!(hex_per_row(400), 32);
    }

    #[test]
    fn layout_is_cached_per_subject_mode_and_width() {
        let v = Viewer::default();
        let a = Arc::new(Dish::Text("hello\nworld".into()));
        let first = v.laid(&a, Mode::Text, 40);
        assert!(Rc::ptr_eq(&first, &v.laid(&a, Mode::Text, 40)));
        assert!(!Rc::ptr_eq(&first, &v.laid(&a, Mode::Text, 30)));
        assert_eq!(v.laid(&a, Mode::Hex, 80).count(), 1);
        assert_eq!(v.laid(&a, Mode::Text, 40).count(), 2);
    }

    #[test]
    fn only_the_first_megabyte_is_laid_out() {
        let big = Arc::new(Dish::Text("x".repeat(MAX_SHOWN + 10)));
        let v = Viewer::default();
        let laid = v.laid(&big, Mode::Text, 100);
        assert!(laid.cut);
        assert_eq!(laid.text.len(), MAX_SHOWN);
        let hex = v.laid(&big, Mode::Hex, 100);
        assert!(hex.cut);
        assert_eq!(hex.bytes.len(), MAX_SHOWN);
    }
}
