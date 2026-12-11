//! Small controls in the workbench's look: square, lined, labelled in
//! capitals. Each returns an element for the caller to key and wire.

use crate::tex::{Art, Tex, art};
use crate::theme::{self, Look};
use rune::{Color, Cursor, El, TextEdit, col, el, row, text, text_input};

/// What a view needs to draw: the colours, the textures and the window's
/// size.
#[derive(Clone, Copy)]
pub struct Ui<'a> {
    pub look: Look,
    pub tex: &'a Tex,
    pub win: (f32, f32),
}

/// `BYTES`: a tiny capital label.
pub fn caps(ui: &Ui, label: impl AsRef<str>) -> El {
    caps_in(label, ui.look.ink3)
}

pub fn caps_in(label: impl AsRef<str>, color: Color) -> El {
    text(label.as_ref().to_uppercase())
        .font(theme::CAPS)
        .color(color)
        .nowrap()
}

/// A lined button with a capital label. `strong` inverts it: ink fill,
/// paper label.
pub fn button(ui: &Ui, key: impl Into<String>, label: &str, strong: bool) -> El {
    let l = &ui.look;
    let (fill, ink, edge) = if strong {
        (l.ink, l.paper, l.ink)
    } else {
        (Color::TRANSPARENT, l.ink, l.rule)
    };
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(26.0)
        .px(10.0)
        .gap(7.0)
        .center()
        .fill(fill)
        .border(1.0, edge)
        .hover(if strong { l.paper.alpha(0.12) } else { l.hover })
        .press(if strong { l.paper.alpha(0.22) } else { l.press })
        .child(caps_in(label, ink).a11y_hidden())
}

/// `⌘K` in a small box.
pub fn keycap(ui: &Ui, keys: &str, on_strong: bool) -> El {
    let l = &ui.look;
    let ink = if on_strong { l.paper } else { l.ink2 };
    row()
        .h(16.0)
        .px(4.0)
        .center()
        .border(1.0, ink.alpha(0.45))
        .child(
            text(keys)
                .font(theme::CAPS.tracking(0.4))
                .color(ink)
                .nowrap(),
        )
        .a11y_hidden()
}

/// A square button holding one pixel glyph. `on` draws it in full ink (or
/// `tint` when given), off in faint ink.
pub fn icon_button(
    ui: &Ui,
    key: impl Into<String>,
    glyph: Art,
    help: &str,
    on: bool,
    tint: Option<Color>,
) -> El {
    let l = &ui.look;
    let color = match (on, tint) {
        (true, Some(c)) => c,
        (true, None) => l.ink,
        (false, _) => l.ink3,
    };
    el().key(key.into())
        .role("button")
        .label(help)
        .help(help)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .size(24.0, 24.0)
        .center()
        .hover(l.hover)
        .press(l.press)
        .child(ui.tex.glyph(glyph, 1.0, color).a11y_hidden())
}

/// A one-line text field over `edit`. The caller adds `.on_edit(..)`.
pub fn field(ui: &Ui, key: impl Into<String>, edit: &TextEdit, placeholder: &str) -> El {
    let l = &ui.look;
    text_input(edit, theme::MONO.lh(24.0))
        .key(key.into())
        .single_line()
        .h(26.0)
        .px(8.0)
        .fill(l.well)
        .border(1.0, l.line)
        .focus_border(l.ink)
        .no_focus_ring()
        .color(l.ink)
        .caret(l.accent, l.selection)
        .placeholder(placeholder, l.ink3)
}

/// The closed face of a pop-up choice: its value and a chevron. The caller
/// opens the menu on press.
pub fn picker(ui: &Ui, key: impl Into<String>, value: &str, label: &str) -> El {
    let l = &ui.look;
    row()
        .key(key.into())
        .role("button")
        .label(format!("{label}: {value}"))
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(26.0)
        .pl(8.0)
        .pr(6.0)
        .gap(6.0)
        .items_center()
        .fill(l.well)
        .border(1.0, l.line)
        .hover(l.hover)
        .press(l.press)
        .child(
            text(value)
                .font(theme::MONO.lh(24.0))
                .color(l.ink)
                .truncate()
                .grow(1.0),
        )
        .child(ui.tex.glyph(art::CHEVRON, 1.0, l.ink2).a11y_hidden())
}

/// A square check box with its label.
pub fn check(ui: &Ui, key: impl Into<String>, on: bool, label: &str) -> El {
    let l = &ui.look;
    let mut mark = el()
        .size(14.0, 14.0)
        .center()
        .border(1.0, if on { l.ink } else { l.rule })
        .fill(if on { l.ink } else { Color::TRANSPARENT });
    if on {
        mark = mark.child(ui.tex.glyph(art::CHECK, 1.0, l.paper));
    }
    row()
        .key(key.into())
        .role("checkbox")
        .label(label)
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(26.0)
        .pr(6.0)
        .gap(7.0)
        .items_center()
        .hover(l.hover)
        .child(mark.a11y_hidden())
        .child(
            text(label)
                .font(theme::SMALL)
                .color(l.ink2)
                .nowrap()
                .a11y_hidden(),
        )
}

/// A capital label over a value, for readouts.
pub fn stat(ui: &Ui, label: &str, value: impl Into<String>) -> El {
    col().gap(3.0).child(caps(ui, label)).child(
        text(value.into())
            .font(theme::DIGITS)
            .color(ui.look.ink)
            .nowrap(),
    )
}

/// A two-segment switch (`TEXT | HEX`); the caller wires each half.
pub fn segment(ui: &Ui, key: impl Into<String>, label: &str, on: bool) -> El {
    let l = &ui.look;
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(22.0)
        .px(9.0)
        .center()
        .fill(if on { l.ink } else { Color::TRANSPARENT })
        .hover(if on { Color::TRANSPARENT } else { l.hover })
        .child(caps_in(label, if on { l.paper } else { l.ink2 }).a11y_hidden())
}

/// `12,345`.
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `4 ms`, `1.2 s`, `<1 ms`.
pub fn duration(d: std::time::Duration) -> String {
    let ms = d.as_secs_f64() * 1000.0;
    if ms < 1.0 {
        "<1 ms".into()
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234567), "1,234,567");
    }

    #[test]
    fn formats_durations() {
        use std::time::Duration;
        assert_eq!(duration(Duration::from_micros(200)), "<1 ms");
        assert_eq!(duration(Duration::from_millis(42)), "42 ms");
        assert_eq!(duration(Duration::from_millis(1250)), "1.2 s");
    }
}
