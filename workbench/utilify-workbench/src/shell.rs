//! The shell around the tools: a rail to switch between them, a title band
//! that moves the window and holds the palette's field and the tool's own
//! controls, the content area, and what floats over it (palette, notices).

use crate::app::App;
use crate::palette;
use crate::tex::{self, CELL};
use crate::theme::{self, BAND_H, RAIL_W};
use crate::tools::{Command, TOOLS};
use crate::widgets::{self, Ui, caps_in};
use rune::{Color, Cursor, Cx, El, Tx, col, el, row, spacer, text};

/// Commands every tool gets in the palette.
pub static COMMANDS: &[Command] = &[
    Command {
        title: "Go to Pipeline",
        detail: "Show the Pipeline tool: input, a chain of operations, output.",
        keys: "⌘1",
        run: |s, _| s.show_tool(0),
    },
    Command {
        title: "Go to Inspect",
        detail: "Show the Inspect tool: look at bytes as text, hex and a histogram.",
        keys: "⌘2",
        run: |s, _| s.show_tool(1),
    },
];

/// Clear space left of the title, in points.
const TITLE_GAP: f32 = 28.0;

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let ui = Ui {
        look: theme::look(cx.system_dark()),
        tex: &s.tex,
        win: cx.window_size(),
    };
    let l = &ui.look;
    cx.foreground(l.ink);
    let tool = s.tool();

    let mut root = row()
        .key("root")
        .w_full()
        .h_full()
        .fill(l.paper)
        .on_drop_files(|s: &mut App, files, tx| (s.tool().open)(s, files, tx))
        .child(rail(s, &ui))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(band(s, &ui))
                .child(
                    el().key(format!("tool-{}", tool.id))
                        .grow(1.0)
                        .min_h(0.0)
                        .w_full()
                        .child((tool.view)(s, &ui)),
                ),
        );
    if let Some(n) = &s.notice {
        root = root.child(notice(&ui, n));
    }
    if let Some(p) = palette::view(s, &ui) {
        root = root.child(p);
    }
    root
}

/// The tools, one square each, under the window's own buttons.
fn rail(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    let mut rail = col()
        .key("rail")
        .w(RAIL_W)
        .h_full()
        .fill(l.panel)
        .border_sides([0.0, 1.0, 0.0, 0.0], l.line)
        // The traffic lights sit over the top of the rail.
        .child(el().h(BAND_H).w_full().window_drag());
    for (i, tool) in TOOLS.iter().enumerate() {
        let on = i == s.tool;
        let ink = if on { l.paper } else { l.ink2 };
        rail = rail.child(
            col()
                .key(format!("rail-{}", tool.id))
                .role("tab")
                .label(tool.name)
                .checked(on)
                .help(format!("{}  ⌘{}", tool.about, i + 1))
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .h(RAIL_W - 6.0)
                .center()
                .gap(8.0)
                .fill(if on { l.ink } else { Color::TRANSPARENT })
                .hover(if on { Color::TRANSPARENT } else { l.hover })
                .press(if on { Color::TRANSPARENT } else { l.press })
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.show_tool(i);
                    tx.instant();
                })
                .child(ui.tex.glyph(tool.glyph, CELL, ink).a11y_hidden())
                .child(caps_in(tool.name, ink).a11y_hidden()),
        );
    }
    rail
}

/// The title band: the tool's name running out into dither, the palette's
/// field, then the tool's controls. Empty parts of it move the window.
fn band(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    let tool = s.tool();
    let field = row()
        .key("omnibox")
        .role("button")
        .label("Search operations and commands")
        .no_window_drag()
        .cursor(Cursor::Pointer)
        .w(300.0)
        .h(28.0)
        .pl(10.0)
        .pr(6.0)
        .gap(8.0)
        .items_center()
        .fill(l.well)
        .border(1.0, l.rule)
        .hover(l.hover)
        .press(l.press)
        .on_press(|s: &mut App, tx: &mut Tx| palette::open_at(s, None, tx))
        .child(
            text("Add an operation, run a command")
                .font(theme::SMALL)
                .color(l.ink3)
                .truncate()
                .grow(1.0),
        )
        .child(widgets::keycap(ui, "⌘K", false));
    row()
        .key("band")
        .h(BAND_H)
        .w_full()
        .items_center()
        .window_drag()
        .fill(l.panel)
        .border_sides([0.0, 0.0, 1.0, 0.0], l.line)
        // Room between the window's buttons, which overhang the rail, and
        // the title.
        .child(el().w(TITLE_GAP).h_full())
        .child(
            row().h_full().px(18.0).items_center().fill(l.ink).child(
                text(tool.name.to_uppercase())
                    .font(theme::TITLE)
                    .color(l.paper)
                    .nowrap(),
            ),
        )
        .child(
            ui.tex
                .ramp(tex::RAMP_SPAN, l.ink)
                .grow(1.0)
                .min_w(0.0)
                .max_w(tex::RAMP_SPAN)
                .h_full(),
        )
        .child(spacer())
        .child(field)
        .child(
            row()
                .no_window_drag()
                .pl(12.0)
                .pr(14.0)
                .gap(8.0)
                .items_center()
                .children((tool.band)(s, ui)),
        )
}

/// A message over the bottom of the window.
fn notice(ui: &Ui, n: &crate::app::Notice) -> El {
    let l = &ui.look;
    let (fill, ink) = if n.problem {
        (l.accent, Color::BLACK)
    } else {
        (l.ink, l.paper)
    };
    let mut bar = row()
        .key("notice")
        .role("status")
        .max_w((ui.win.0 - RAIL_W - 80.0).max(240.0))
        .py(9.0)
        .pl(14.0)
        .pr(if n.problem { 6.0 } else { 14.0 })
        .gap(12.0)
        .items_center()
        .fill(fill)
        .child(caps_in(
            if n.problem { "problem" } else { "done" },
            ink.alpha(0.6),
        ))
        .child(
            text(n.text.as_str())
                .font(theme::LABEL)
                .color(ink)
                .wrap()
                .shrink(),
        );
    if n.problem {
        bar = bar.child(
            el().key("notice-dismiss")
                .role("button")
                .label("Dismiss")
                .cursor(Cursor::Pointer)
                .size(24.0, 24.0)
                .center()
                .hover(Color::BLACK.alpha(0.12))
                .on_press(|s: &mut App, tx: &mut Tx| {
                    s.notice = None;
                    tx.instant();
                })
                .child(ui.tex.glyph(tex::art::CLOSE, 1.0, ink)),
        );
    }
    row()
        .key("notice-layer")
        .pin(Some(RAIL_W), None, Some(0.0), Some(22.0))
        .justify_center()
        .transition(rune::Transition::none())
        .child(bar)
}
