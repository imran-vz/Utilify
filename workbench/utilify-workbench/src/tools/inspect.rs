//! The Inspect tool: look at some bytes. A source (typed text or a file),
//! what it is made of (size, kind, entropy, which byte values occur) and
//! the bytes themselves as text or hex.
//!
//! It is the second tool mostly to keep the shell honest: it shares the
//! rail, the band, the palette and the inspector view with Pipeline and
//! nothing else.

use crate::app::{self, App};
use crate::engine::Summary;
use crate::inspector::{self, Subject, Viewer};
use crate::tex;
use crate::theme::{self, RAIL_W};
use crate::tools::{Command, file_name};
use crate::widgets::{self, Ui, caps, caps_in, thousands};
use rune::{
    El, ImageFilter, Pixels, ScrollSpec, TextEdit, Tx, auto_grow, col, el, row, spacer, text,
    text_input,
};
use std::path::PathBuf;
use std::sync::Arc;
use utilify_chef::Dish;
use utilify_core::format;

/// Width of the left column.
const SIDE: f32 = 420.0;
/// Rows of cells in the histogram.
const HIST_ROWS: u32 = 40;
/// Typed text is analysed this long after the last key.
const DELAY: f64 = 0.12;

/// How often each byte value occurs.
pub struct Histogram {
    /// Distinct values present.
    pub distinct: usize,
    /// The most common values, most common first.
    pub top: Vec<(u8, u64)>,
    pub pixels: Pixels,
}

impl Histogram {
    pub fn of(bytes: &[u8]) -> Histogram {
        let mut counts = [0u64; 256];
        for &b in bytes {
            counts[b as usize] += 1;
        }
        let max = counts.iter().copied().max().unwrap_or(0).max(1) as f32;
        // Square root, so rare bytes still show beside common ones.
        let heights: Vec<f32> = counts.iter().map(|&c| (c as f32 / max).sqrt()).collect();
        let mut top: Vec<(u8, u64)> = counts
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .map(|(b, &c)| (b as u8, c))
            .collect();
        let distinct = top.len();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        top.truncate(8);
        Histogram {
            distinct,
            top,
            pixels: tex::bars(&heights, HIST_ROWS),
        }
    }
}

/// A byte as it reads in a table: `41 A`, `0a ↵`, `ff`.
pub fn byte_name(b: u8) -> String {
    match b {
        b'\n' => "0a  \\n".into(),
        b'\r' => "0d  \\r".into(),
        b'\t' => "09  \\t".into(),
        b' ' => "20  space".into(),
        0x21..=0x7e => format!("{b:02x}  {}", b as char),
        _ => format!("{b:02x}"),
    }
}

pub struct Inspect {
    pub input: TextEdit,
    /// A file's name, when the bytes came from one.
    pub file: Option<String>,
    pub dish: Arc<Dish>,
    pub summary: Summary,
    pub strip: Pixels,
    pub histogram: Histogram,
    pub viewer: Viewer,
    /// Typed text changed and hasn't been analysed yet.
    changed: bool,
    due: Option<f64>,
}

impl Default for Inspect {
    fn default() -> Self {
        let mut input = TextEdit::new("");
        input.set_return_inserts_newline(true);
        let dish = Arc::new(Dish::Bytes(vec![]));
        Inspect {
            input,
            file: None,
            summary: Summary::of(&dish),
            strip: tex::strip(&[]),
            histogram: Histogram::of(&[]),
            dish,
            viewer: Viewer::default(),
            changed: false,
            due: None,
        }
    }
}

impl Inspect {
    /// Look at `bytes`, from a file called `name` or (with `None`) the
    /// text field.
    pub fn set(&mut self, name: Option<String>, bytes: Vec<u8>) {
        self.histogram = Histogram::of(&bytes);
        self.dish = Arc::new(Dish::Bytes(bytes));
        self.summary = Summary::of(&self.dish);
        self.strip = tex::strip(&self.summary.strip);
        self.file = name;
        self.changed = false;
        self.due = None;
    }

    /// Set the typed text and analyse it now.
    pub fn set_text(&mut self, text: &str) {
        self.input.replace_text(text);
        self.set(None, text.as_bytes().to_vec());
    }

    fn analyse_typed(&mut self) {
        let bytes = self.input.text.as_bytes().to_vec();
        self.set(None, bytes);
    }

    pub fn clear(&mut self) {
        self.input.replace_text_recorded("");
        self.set(None, vec![]);
    }
}

pub static COMMANDS: &[Command] = &[
    Command {
        title: "Open file to inspect",
        detail: "Look at a file's bytes.",
        keys: "⌘O",
        run: app::open_file,
    },
    Command {
        title: "Inspect the pipeline's output",
        detail: "Look at what the Pipeline tool last produced.",
        keys: "",
        run: from_pipeline,
    },
    Command {
        title: "Clear inspected bytes",
        detail: "Empty the Inspect tool.",
        keys: "",
        run: |s, _| s.inspect.clear(),
    },
];

pub fn commands() -> &'static [Command] {
    COMMANDS
}

fn from_pipeline(s: &mut App, _: &mut Tx) {
    match s.pipeline.bytes_of(crate::tools::pipeline::Sel::Output) {
        Some(bytes) => {
            s.inspect.set(Some("Pipeline output".into()), bytes);
            s.show_tool(1);
        }
        None => s.warn("The pipeline has no output yet"),
    }
}

pub fn open_files(s: &mut App, files: &[PathBuf], _: &mut Tx) {
    let Some(path) = files.first().cloned() else {
        return;
    };
    let name = file_name(&path);
    let Some(me) = s.me.clone() else {
        match std::fs::read(&path) {
            Ok(bytes) => s.inspect.set(Some(name), bytes),
            Err(e) => s.warn(format!("Couldn't open {name}: {e}")),
        }
        return;
    };
    // Reading and counting both happen off the UI thread.
    let _ = rune::task::spawn("inspect-file", move || {
        let result = std::fs::read(&path);
        me.update(move |s: &mut App, _| match result {
            Ok(bytes) => s.inspect.set(Some(name), bytes),
            Err(e) => s.warn(format!("Couldn't open {name}: {e}")),
        });
    });
}

pub fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let i = &mut s.inspect;
    if i.changed {
        i.changed = false;
        i.due = Some(now + DELAY);
    }
    match i.due {
        Some(t) if now >= t => {
            i.analyse_typed();
            true
        }
        Some(t) => {
            tx.wake_at(t);
            false
        }
        None => false,
    }
}

pub fn band(s: &App, ui: &Ui) -> Vec<El> {
    let mut out = vec![
        caps(
            ui,
            format!(
                "{} · {}",
                format::bytes(s.inspect.summary.bytes as u64),
                s.inspect.summary.kind.label()
            ),
        )
        .key("inspect-state"),
        widgets::button(ui, "inspect-open", "Open file", false)
            .help("Look at a file's bytes  ⌘O")
            .on_press(app::open_file),
    ];
    // Borrow the output to check it; copying happens only on press.
    if matches!(
        s.pipeline.output(),
        crate::tools::pipeline::Output::Data(dish, _) if !dish.is_empty()
    ) {
        out.insert(
            1,
            widgets::button(ui, "inspect-pipeline", "From pipeline", false)
                .help("Look at the Pipeline tool's output")
                .on_press(from_pipeline),
        );
    }
    out
}

fn viewer(s: &mut App) -> &mut Viewer {
    &mut s.inspect.viewer
}

pub fn view(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    let i = &s.inspect;
    let width = (ui.win.0 - RAIL_W - SIDE - 1.0).max(320.0);
    let subject = Subject {
        tag: match &i.file {
            Some(_) => "File".into(),
            None => "Typed".into(),
        },
        title: i.file.clone().unwrap_or_else(|| "Text".into()),
        dish: Some(&i.dish),
        summary: Some(&i.summary),
        message: i.dish.is_empty().then(|| {
            (
                false,
                "Nothing to inspect".to_string(),
                "Type on the left, open a file, or drop one on the window.".to_string(),
            )
        }),
        took: None,
    };
    row()
        .w_full()
        .h_full()
        .child(
            col()
                .key("inspect-side")
                .w(SIDE)
                .h_full()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .padding(20.0)
                        .gap(20.0)
                        .child(source(s, ui))
                        .child(histogram(ui, i))
                        .child(common(ui, i)),
                ),
        )
        .child(el().w(1.0).h_full().fill(l.line))
        .child(inspector::view(
            ui,
            &i.viewer,
            &subject,
            width,
            viewer,
            vec![],
        ))
}

/// A lined box with a caps heading.
fn panel(ui: &Ui, heading: &str, note: String) -> El {
    let l = &ui.look;
    col().fill(l.panel).border(1.0, l.rule).child(
        row()
            .h(32.0)
            .px(12.0)
            .items_center()
            .child(caps_in(heading, l.ink2))
            .child(spacer())
            .child(caps(ui, note)),
    )
}

fn source(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    let i = &s.inspect;
    let note = match &i.file {
        Some(_) => "file".to_string(),
        None => "typed".to_string(),
    };
    let body = match &i.file {
        Some(name) => row()
            .px(12.0)
            .pb(12.0)
            .gap(12.0)
            .items_center()
            .child(
                col()
                    .gap(2.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        text(name.as_str())
                            .font(theme::NAME)
                            .color(l.ink)
                            .truncate(),
                    )
                    .child(
                        text(format::bytes(i.summary.bytes as u64))
                            .font(theme::SMALL)
                            .color(l.ink2),
                    ),
            )
            .child(
                widgets::button(ui, "inspect-type", "Type instead", false).on_press(
                    |s: &mut App, tx: &mut Tx| {
                        s.inspect.analyse_typed();
                        tx.instant();
                    },
                ),
            ),
        None => auto_grow(
            text_input(&i.input, theme::MONO)
                .key("inspect-input")
                .label("Bytes to inspect")
                .w_full()
                .px(12.0)
                .pb(10.0)
                .color(l.ink)
                .caret(l.accent, l.selection)
                .no_focus_ring()
                .wrap_anywhere()
                .return_inserts_newline(true)
                .placeholder("Type or paste, or drop a file on the window", l.ink3)
                .on_edit(|s: &mut App| &mut s.inspect.input)
                .on_input_change(|s: &mut App, _: &mut Tx| s.inspect.changed = true),
            4,
            12,
        )
        .w_full(),
    };
    panel(ui, "Source", note).key("inspect-source").child(body)
}

fn histogram(ui: &Ui, i: &Inspect) -> El {
    let l = &ui.look;
    // 256 columns at 1.5 pt would blur; one point per value is exact at 1×
    // and 2×, so the chart is 256 pt wide and sits beside its scale.
    let (w, h) = (256.0, HIST_ROWS as f32 * 2.0);
    panel(
        ui,
        "Byte values",
        format!("{} of 256 used", i.histogram.distinct),
    )
    .key("inspect-hist")
    .child(
        col()
            .px(12.0)
            .pb(12.0)
            .gap(4.0)
            .child(
                el().size(w, h)
                    .fill(l.ink.alpha(0.05))
                    .pixels(&i.histogram.pixels)
                    .pixels_tint(l.ink)
                    .image_filter(ImageFilter::Nearest),
            )
            .child(
                row()
                    .w(w)
                    .child(caps(ui, "00"))
                    .child(spacer())
                    .child(caps(ui, "40"))
                    .child(spacer())
                    .child(caps(ui, "80"))
                    .child(spacer())
                    .child(caps(ui, "c0"))
                    .child(spacer())
                    .child(caps(ui, "ff")),
            )
            .child(
                row()
                    .pt(8.0)
                    .gap(12.0)
                    .items_center()
                    .child(caps(ui, "entropy"))
                    .child(
                        el().size(tex::STRIP_W, tex::STRIP_H)
                            .fill(l.ink.alpha(0.05))
                            .child(tex::strip_el(&i.strip, l.ink)),
                    )
                    .child(caps_in(format!("{:.2} bits", i.summary.entropy), l.ink2)),
            ),
    )
}

/// The most common byte values, each with a bar.
fn common(ui: &Ui, i: &Inspect) -> El {
    let l = &ui.look;
    let total = i.summary.bytes.max(1) as f32;
    let most = i.histogram.top.first().map_or(1, |t| t.1) as f32;
    let mut list = col().px(12.0).pb(12.0).gap(2.0);
    if i.histogram.top.is_empty() {
        list = list.child(text("No bytes yet").font(theme::SMALL).color(l.ink3));
    }
    for &(byte, count) in &i.histogram.top {
        let share = (count as f32 / most).clamp(0.02, 1.0);
        list = list.child(
            row()
                .h(20.0)
                .gap(10.0)
                .items_center()
                .child(
                    text(byte_name(byte))
                        .font(theme::MONO_SMALL)
                        .color(l.ink)
                        .nowrap()
                        .w(84.0),
                )
                .child(
                    // The bar and the rest of its track share the width.
                    row()
                        .grow(1.0)
                        .h(8.0)
                        .child(ui.tex.shade(0.5, l.ink).h(8.0).grow(share))
                        .child(el().grow(1.0 - share)),
                )
                .child(
                    text(format!(
                        "{}  {:.1}%",
                        thousands(count as usize),
                        count as f32 / total * 100.0
                    ))
                    .font(theme::MONO_SMALL)
                    .color(l.ink2)
                    .nowrap(),
                ),
        );
    }
    panel(ui, "Most common", String::new())
        .key("inspect-common")
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_bytes() {
        let h = Histogram::of(b"aab\n");
        assert_eq!(h.distinct, 3);
        assert_eq!(h.top[0], (b'a', 2));
        // Ties go in byte order.
        assert_eq!(h.top[1], (b'\n', 1));
        assert_eq!(h.top[2], (b'b', 1));
    }

    #[test]
    fn empty_input_has_no_bytes() {
        let h = Histogram::of(&[]);
        assert_eq!(h.distinct, 0);
        assert!(h.top.is_empty());
    }

    #[test]
    fn names_bytes() {
        assert_eq!(byte_name(b'A'), "41  A");
        assert_eq!(byte_name(b'\n'), "0a  \\n");
        assert_eq!(byte_name(0xff), "ff");
    }

    #[test]
    fn typed_text_and_files_are_inspected() {
        let mut i = Inspect::default();
        i.set_text("hello");
        assert_eq!(i.summary.bytes, 5);
        assert!(i.file.is_none());
        i.set(Some("a.bin".into()), vec![0, 1, 2]);
        assert_eq!(i.summary.bytes, 3);
        assert_eq!(i.file.as_deref(), Some("a.bin"));
        i.clear();
        assert_eq!(i.summary.bytes, 0);
    }
}
