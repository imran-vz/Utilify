//! The deck's controls: plain rectangles, one-pixel outlines, the pressed
//! or chosen thing inverted. Nothing here knows about the data.

use super::Deck;
use super::draw;
use super::theme::{Ink, ty};
use rune::{El, Tx, col, el, row, spacer, text};
use utilify_core::settings::Settings;

/// Corner radius of modules and of controls.
pub const R_MODULE: f32 = 7.0;
pub const R_CONTROL: f32 = 3.0;
/// Height of buttons, steppers and segments.
pub const CONTROL_H: f32 = 22.0;

/// What a control does when pressed.
pub type Act = std::rc::Rc<dyn Fn(&mut Deck, &mut Tx)>;

pub fn act(f: impl Fn(&mut Deck, &mut Tx) + 'static) -> Act {
    std::rc::Rc::new(f)
}

/// An action that changes one setting.
pub fn set(f: fn(&mut Settings)) -> Act {
    act(move |d, _| d.run(move |m| m.update_settings(f)))
}

fn pressed(el: El, a: &Act) -> El {
    let a = a.clone();
    el.on_press(move |d: &mut Deck, tx: &mut Tx| a(d, tx))
}

/// A section heading: `SPEED TEST`.
pub fn head(k: &Ink, label: &str) -> El {
    text(label.to_uppercase()).font(ty::HEAD).color(k.faint)
}

/// A heading with something on its right.
pub fn head_row(k: &Ink, label: &str, right: El) -> El {
    row()
        .w_full()
        .center_y()
        .child(head(k, label))
        .child(spacer())
        .child(right)
}

/// A hairline across a module.
pub fn rule(k: &Ink) -> El {
    el().w_full().h(1.0).fill(k.rule)
}

/// A module's name in the pixel face behind its number key:
/// `[1] NETWORK`. `cell` is the size of a glyph pixel in points.
pub fn tag(d: &Deck, k: &Ink, digit: char, name: &str, cell: f32, active: bool) -> El {
    let tint = if active { k.accent } else { k.ink };
    let cap = d.plates.plate(
        &format!("cap/{digit}/{cell}"),
        cell,
        9,
        11,
        digit,
        tint,
        |c| {
            c.fill(0, 0, 9, 11);
            draw::cut_text(c, 2, 2, &digit.to_string(), 1);
        },
    );
    row()
        .center_y()
        .gap(4.0 * cell)
        .child(cap)
        .child(
            d.plates
                .text(&format!("tag/{name}/{cell}"), cell, name, tint),
        )
}

/// An outlined button. `primary` inverts it; without an action it is
/// dimmed and does nothing.
pub fn button(k: &Ink, key: &str, label: &str, primary: bool, a: Option<Act>) -> El {
    let enabled = a.is_some();
    let (fill, ink) = if primary && enabled {
        (k.ink, k.ground)
    } else {
        (k.face, k.ink)
    };
    let mut b = el()
        .key(key)
        .role("button")
        .label(label)
        .h(CONTROL_H)
        .px(9.0)
        .center()
        .radius(R_CONTROL)
        .fill(fill)
        .border(1.0, if enabled { k.ink } else { k.line })
        .child(
            text(label.to_uppercase())
                .font(ty::KEY)
                .color(ink)
                .a11y_hidden(),
        );
    match &a {
        Some(a) => {
            b = pressed(b, a)
                .hover_fill(if primary { k.dim } else { k.lift })
                .press_fill(if primary { k.faint } else { k.line });
        }
        None => b = b.opacity(0.4).disabled(true),
    }
    b
}

/// A button in the accent, for ending or stopping something.
pub fn button_accent(k: &Ink, key: &str, label: &str, a: Act) -> El {
    pressed(
        el().key(key)
            .role("button")
            .label(label)
            .h(CONTROL_H)
            .px(9.0)
            .center()
            .radius(R_CONTROL)
            .border(1.0, k.accent)
            .hover_fill(k.lift)
            .child(
                text(label.to_uppercase())
                    .font(ty::KEY)
                    .color(k.accent)
                    .a11y_hidden(),
            ),
        &a,
    )
}

/// A two-state switch. Without an action it is dimmed.
pub fn toggle(d: &Deck, k: &Ink, key: &str, label: &str, on: bool, a: Option<Act>) -> El {
    let plate = d.plates.plate(
        if on { "toggle/on" } else { "toggle/off" },
        2.0,
        14,
        7,
        on,
        if on { k.ink } else { k.dim },
        |c| draw::toggle(c, on),
    );
    let mut t = el()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .padding(4.0)
        .radius(R_CONTROL)
        .child(plate);
    match &a {
        Some(a) => t = pressed(t, a).hover_fill(k.lift),
        None => t = t.opacity(0.4).disabled(true),
    }
    t
}

fn step_button(k: &Ink, key: String, label: &str, glyph: &str, a: Option<Act>) -> El {
    let mut b = el()
        .key(key)
        .role("button")
        .label(label)
        .size(CONTROL_H, CONTROL_H)
        .center()
        .child(
            text(glyph)
                .font(ty::NUM_STRONG)
                .color(if a.is_some() { k.ink } else { k.faint })
                .a11y_hidden(),
        );
    match &a {
        Some(a) => b = pressed(b, a).hover_fill(k.lift).press_fill(k.line),
        None => b = b.disabled(true),
    }
    b
}

/// A value between a minus and a plus (or, with `arrows`, a previous and
/// a next). A side without an action is at its limit.
pub fn stepper(
    k: &Ink,
    key: &str,
    value: &str,
    width: f32,
    arrows: bool,
    minus: Option<Act>,
    plus: Option<Act>,
) -> El {
    let (less, more, less_label, more_label) = if arrows {
        ("‹", "›", "Previous", "Next")
    } else {
        ("−", "+", "Less", "More")
    };
    row()
        .key(key)
        .w(width)
        .h(CONTROL_H)
        .center_y()
        .radius(R_CONTROL)
        .border(1.0, k.line)
        .clip_rounded(R_CONTROL)
        .child(step_button(
            k,
            format!("{key}/less"),
            less_label,
            less,
            minus,
        ))
        .child(el().w(1.0).h_full().fill(k.line))
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .center()
                .px(4.0)
                .child(text(value).font(ty::NUM).color(k.ink).truncate()),
        )
        .child(el().w(1.0).h_full().fill(k.line))
        .child(step_button(
            k,
            format!("{key}/more"),
            more_label,
            more,
            plus,
        ))
}

/// One choice out of a few, side by side; the chosen one is inverted. A
/// choice without an action can't be picked.
pub fn segmented(k: &Ink, key: &str, choices: Vec<(String, Option<Act>)>, chosen: usize) -> El {
    let mut r = row()
        .key(key)
        .h(CONTROL_H)
        .radius(R_CONTROL)
        .border(1.0, k.line)
        .clip_rounded(R_CONTROL);
    for (i, (label, a)) in choices.into_iter().enumerate() {
        if i > 0 {
            r = r.child(el().w(1.0).h_full().fill(k.line));
        }
        let on = i == chosen;
        let mut seg = el()
            .key(format!("{key}/{i}"))
            .role("button")
            .label(label.clone())
            .checked(on)
            .grow(1.0)
            .h_full()
            .px(8.0)
            .center()
            .fill(if on { k.ink } else { k.face })
            .child(
                text(label.to_uppercase())
                    .font(ty::KEY)
                    .color(if on {
                        k.ground
                    } else if a.is_some() {
                        k.ink
                    } else {
                        k.faint
                    })
                    .a11y_hidden(),
            );
        if let (false, Some(a)) = (on, &a) {
            seg = pressed(seg, a).hover_fill(k.lift);
        }
        r = r.child(seg);
    }
    r
}

/// A settings row: what it is on the left, with a line of detail, and its
/// control on the right.
pub fn setting(k: &Ink, title: &str, detail: Option<String>, control: El) -> El {
    let mut words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(1.0)
        .child(text(title).font(ty::BODY).color(k.ink).truncate());
    if let Some(d) = detail {
        words = words.child(text(d).font(ty::SMALL).color(k.faint).truncate());
    }
    row()
        .w_full()
        .min_h(30.0)
        .py(3.0)
        .gap(10.0)
        .center_y()
        .child(words)
        .child(control)
}

/// [`setting`] with a switch that flips one setting. `enabled: false` dims
/// the row and locks the switch.
#[allow(clippy::too_many_arguments)]
pub fn switch_row(
    d: &Deck,
    k: &Ink,
    key: &str,
    title: &str,
    detail: Option<String>,
    on: bool,
    enabled: bool,
    flip: fn(&mut Settings),
) -> El {
    let r = setting(
        k,
        title,
        detail,
        toggle(d, k, key, title, on && enabled, enabled.then(|| set(flip))),
    );
    if enabled { r } else { r.opacity(0.45) }
}

/// A label and its value on one line.
pub fn pair(k: &Ink, label: &str, value: El) -> El {
    row()
        .w_full()
        .center_y()
        .gap(8.0)
        .child(text(label).font(ty::SMALL).color(k.dim))
        .child(spacer())
        .child(value)
}

/// A number in the mono face.
pub fn num(k: &Ink, value: impl Into<String>) -> El {
    text(value.into()).font(ty::NUM).color(k.ink)
}

/// A small outlined word: `LIVE`, `OFFLINE`.
pub fn chip(k: &Ink, label: &str, alarm: bool) -> El {
    let c = if alarm { k.accent } else { k.dim };
    el().h(14.0)
        .px(5.0)
        .center()
        .radius(2.0)
        .border(1.0, if alarm { k.accent } else { k.line })
        .child(text(label.to_uppercase()).font(ty::HEAD).color(c))
}

/// How loud a notice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Worth knowing.
    Note,
    /// Needs doing something about.
    Alarm,
}

/// A notice across a module: a title, what it means, and what can be done.
pub fn banner(k: &Ink, tone: Tone, title: &str, notes: Vec<El>, actions: Vec<El>) -> El {
    let edge = match tone {
        Tone::Note => k.dim,
        Tone::Alarm => k.accent,
    };
    let mut words = col().grow(1.0).min_w(0.0).gap(3.0).child(
        text(title)
            .font(ty::STRONG)
            .color(if tone == Tone::Alarm { k.accent } else { k.ink })
            .wrap(),
    );
    for n in notes {
        words = words.child(n);
    }
    let mut b = row()
        .w_full()
        .gap(10.0)
        .padding(9.0)
        .radius(R_CONTROL)
        .border(1.0, k.line)
        .child(el().w(3.0).self_stretch().fill(edge))
        .child(words);
    if !actions.is_empty() {
        b = b.child(row().gap(6.0).self_center().children(actions));
    }
    b
}

/// A paragraph inside a [`banner`].
pub fn note(k: &Ink, s: impl Into<String>) -> El {
    text(s.into()).font(ty::SMALL).color(k.dim).wrap()
}

/// A shell command that copies itself when pressed.
pub fn command(k: &Ink, key: &str, cmd: &str) -> El {
    let copy = cmd.to_string();
    row()
        .key(key)
        .role("button")
        .label(format!("Copy {cmd}"))
        .h(CONTROL_H)
        .px(7.0)
        .gap(8.0)
        .center_y()
        .radius(R_CONTROL)
        .fill(k.lift)
        .hover_fill(k.line)
        .child(text(cmd).font(ty::NUM_SMALL).color(k.ink).truncate())
        .child(text("COPY").font(ty::HEAD).color(k.faint))
        .on_press(move |d: &mut Deck, tx: &mut Tx| {
            tx.copy(copy.clone());
            d.toast(tx, "Copied. Paste it into Terminal.", None);
        })
}

/// A module's empty state: a field of dots with a line or two over it.
pub fn empty(d: &Deck, k: &Ink, id: &str, w: f32, h: f32, title: &str, detail: &str) -> El {
    let (tw, th) = ((w / 2.0).floor() as i32, (h / 2.0).floor() as i32);
    el().size(w, h)
        .child(
            d.plates
                .plate(&format!("fog/{id}"), 2.0, tw, th, (), k.faint, |c| {
                    draw::fog(c, tw, th)
                })
                .absolute(0.0, 0.0),
        )
        .child(
            el().absolute(0.0, 0.0).size(w, h).center().child(
                // A plain ground under the words, so the dots don't run
                // through them.
                col()
                    .center()
                    .gap(3.0)
                    .px(10.0)
                    .py(6.0)
                    .max_w(w - 24.0)
                    .fill(k.face)
                    .child(text(title).font(ty::STRONG).color(k.ink))
                    .child(
                        text(detail)
                            .font(ty::SMALL)
                            .color(k.dim)
                            .wrap()
                            .align(rune::Align::Center),
                    ),
            ),
        )
}
