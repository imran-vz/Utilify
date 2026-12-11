//! The Pipeline tool on screen: one column read top to bottom like a signal
//! chain (input, each step with its arguments and a preview of what it
//! produced, output) along a numbered spine, and beside it the inspector
//! showing all of the selected stage's data.

use super::{InputFile, Output, Pipeline, Sel, StepView, args};
use crate::app::{self, App};
use crate::engine::{Outcome, StageOut, Summary};
use crate::inspector::{self, Subject, Viewer};
use crate::palette;
use crate::tex::{self, art};
use crate::theme::{self, Look, RAIL_W};
use crate::tools::{Command, file_name};
use crate::widgets::{self, Ui, caps, caps_in, thousands};
use rune::{
    Color, Cursor, El, FileDialogOptions, Pixels, ScrollSpec, Tx, auto_grow, col, el, row, spacer,
    text, text_input,
};
use std::path::PathBuf;
use utilify_chef::Recipe;
use utilify_core::format;

/// Width of the spine: stage numbers and the line joining them.
const SPINE: f32 = 46.0;
/// Height of a card's header.
const HEAD: f32 = 36.0;

pub static COMMANDS: &[Command] = &[
    Command {
        title: "Bake",
        detail: "Run the whole chain again from the input.",
        keys: "⌘↵",
        run: app::bake,
    },
    Command {
        title: "Open file as input",
        detail: "Use a file's bytes as the input, as they are, without decoding.",
        keys: "⌘O",
        run: app::open_file,
    },
    Command {
        title: "Paste recipe",
        detail: "Replace the steps with a recipe from the clipboard: CyberChef JSON, chef format or a CyberChef link. A link's input comes along too.",
        keys: "",
        run: paste_recipe,
    },
    Command {
        title: "Copy recipe",
        detail: "Copy the steps in CyberChef's chef format.",
        keys: "",
        run: copy_recipe,
    },
    Command {
        title: "Clear recipe",
        detail: "Remove every step.",
        keys: "",
        run: |s, _| s.pipeline.clear_recipe(),
    },
    Command {
        title: "Turn auto bake on or off",
        detail: "Bake again after every change, or only when asked.",
        keys: "",
        run: |s, _| {
            let on = !s.pipeline.auto_bake;
            s.pipeline.set_auto_bake(on);
        },
    },
    Command {
        title: "Use output as input",
        detail: "Replace the input with the output. Binary output stays bytes.",
        keys: "",
        run: output_to_input,
    },
    Command {
        title: "Copy output",
        detail: "Copy all of the output.",
        keys: "",
        run: |s, tx| copy(s, Sel::Output, tx),
    },
    Command {
        title: "Save output",
        detail: "Save all of the output to a file.",
        keys: "",
        run: |s, tx| save(s, Sel::Output, tx),
    },
    Command {
        title: "Clear input",
        detail: "Empty the input.",
        keys: "",
        run: |s, _| s.pipeline.clear_input(),
    },
];

pub fn commands() -> &'static [Command] {
    COMMANDS
}

// ---- actions ---------------------------------------------------------------

pub fn copy_recipe(s: &mut App, tx: &mut Tx) {
    if s.pipeline.steps.is_empty() {
        s.warn("There are no steps to copy");
        return;
    }
    tx.copy(s.pipeline.recipe().to_chef());
    s.say("Recipe copied in chef format");
}

/// Replace the recipe with one from the clipboard. A CyberChef URL's input
/// comes along too.
pub fn paste_recipe(_: &mut App, tx: &mut Tx) {
    tx.read_clipboard(|s: &mut App, content, _| {
        let text = content.text();
        if text.trim().is_empty() {
            s.warn("The clipboard has no text to paste");
            return;
        }
        match Recipe::parse(text) {
            Ok(recipe) if !recipe.steps.is_empty() => {
                s.pipeline.load_recipe(recipe);
                if let Some(input) = utilify_chef::recipe::url_input(text) {
                    s.pipeline.set_input_bytes("URL input".into(), input);
                }
                s.say("Recipe pasted");
            }
            Ok(_) => s.warn(
                "The clipboard has no recipe. Copy a CyberChef recipe, its chef format or URL first.",
            ),
            Err(e) => s.warn(format!("Couldn't read the recipe: {e}")),
        }
    });
}

fn output_to_input(s: &mut App, _: &mut Tx) {
    if s.pipeline.output_to_input() {
        s.pipeline.selected = Sel::Output;
    } else {
        s.warn("There is no output to use yet");
    }
}

fn copy(s: &mut App, sel: Sel, tx: &mut Tx) {
    match s.pipeline.bytes_of(sel) {
        Some(bytes) => {
            let n = bytes.len();
            tx.copy(utilify_chef::dish::bytes_to_text(&bytes).into_owned());
            s.say(format!("Copied {}", format::bytes(n as u64)));
        }
        None => s.warn("There is nothing to copy here yet"),
    }
}

fn save(s: &mut App, sel: Sel, tx: &mut Tx) {
    let Some(bytes) = s.pipeline.bytes_of(sel) else {
        s.warn("There is nothing to save here yet");
        return;
    };
    let name = if std::str::from_utf8(&bytes).is_ok() {
        "output.txt"
    } else {
        "output.bin"
    };
    let options = FileDialogOptions {
        title: "Save".into(),
        directory: downloads(),
        file_name: Some(name.into()),
        ..Default::default()
    };
    tx.save_file(options, move |s: &mut App, result, _| match result {
        Ok(Some(path)) => write_file(s, path, bytes),
        Ok(None) => {}
        Err(e) => s.warn(format!("Couldn't show the save dialog: {e}")),
    });
}

fn downloads() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Downloads"))
}

/// Write off the UI thread and say how it went.
fn write_file(s: &mut App, path: PathBuf, bytes: Vec<u8>) {
    let name = file_name(&path);
    let Some(me) = s.me.clone() else {
        match std::fs::write(&path, &bytes) {
            Ok(()) => s.say(format!("Saved {name}")),
            Err(e) => s.warn(format!("Couldn't save {name}: {e}")),
        }
        return;
    };
    let _ = rune::task::spawn("save-output", move || {
        let result = std::fs::write(&path, &bytes);
        me.update(move |s: &mut App, _| match result {
            Ok(()) => s.say(format!("Saved {name}")),
            Err(e) => s.warn(format!("Couldn't save {name}: {e}")),
        });
    });
}

/// Use the first of `files` as the input, read off the UI thread.
pub fn open_files(s: &mut App, files: &[PathBuf], _: &mut Tx) {
    let Some(path) = files.first().cloned() else {
        return;
    };
    let name = file_name(&path);
    let Some(me) = s.me.clone() else {
        match std::fs::read(&path) {
            Ok(bytes) => s.pipeline.set_input_bytes(name, bytes),
            Err(e) => s.warn(format!("Couldn't open {name}: {e}")),
        }
        return;
    };
    let _ = rune::task::spawn("open-input", move || {
        let result = std::fs::read(&path);
        me.update(move |s: &mut App, _| match result {
            Ok(bytes) => {
                s.pipeline.set_input_bytes(name, bytes);
                s.pipeline.selected = Sel::Input;
            }
            Err(e) => s.warn(format!("Couldn't open {name}: {e}")),
        });
    });
}

/// The session's save timer and the busy light.
pub fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let p = &mut s.pipeline;
    if p.save_wanted {
        // Each change pushes the save back.
        p.save_wanted = false;
        p.save_at = Some(now + super::SAVE_DELAY.as_secs_f64());
    }
    match p.save_at {
        Some(t) if now >= t => p.save_soon(),
        Some(t) => tx.wake_at(t),
        None => {}
    }
    if !p.baking {
        return false;
    }
    match p.busy_at {
        None => {
            let t = now + super::BUSY_AFTER.as_secs_f64();
            p.busy_at = Some(t);
            tx.wake_at(t);
            false
        }
        Some(t) if now >= t && !p.busy => {
            p.busy = true;
            true
        }
        Some(t) => {
            if !p.busy {
                tx.wake_at(t);
            }
            false
        }
    }
}

// ---- the title band ----------------------------------------------------------

pub fn band(s: &App, ui: &Ui) -> Vec<El> {
    let p = &s.pipeline;
    let l = &ui.look;
    let n = p.steps.len();
    let state = if p.busy {
        caps_in("baking", l.accent)
    } else if p.has_unbaked_changes() {
        caps_in("not baked", l.accent)
    } else {
        let took = p.last_took.map(widgets::duration).unwrap_or_default();
        caps(
            ui,
            format!("{n} {} · {took}", if n == 1 { "step" } else { "steps" }),
        )
    };
    vec![
        state.key("bake-state").w(104.0).align(rune::Align::End),
        widgets::check(ui, "auto-bake", p.auto_bake, "Auto")
            .help("Bake again after every change")
            .on_press(|s: &mut App, tx: &mut Tx| {
                let on = !s.pipeline.auto_bake;
                s.pipeline.set_auto_bake(on);
                tx.instant();
            }),
        widgets::button(ui, "bake", "Bake", true)
            .help("Run the whole chain again")
            .child(widgets::keycap(ui, "⌘↵", true))
            .on_press(app::bake),
    ]
}

// ---- the tool ----------------------------------------------------------------

/// Width of the inspector for a window `win_w` points wide.
fn inspector_w(win_w: f32) -> f32 {
    ((win_w - RAIL_W) * 0.38).clamp(340.0, 640.0).round()
}

pub fn view(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    row()
        .w_full()
        .h_full()
        .child(flow(s, ui))
        .child(el().w(1.0).h_full().fill(l.line))
        .child(inspect(s, ui, inspector_w(ui.win.0)))
}

/// The chain.
fn flow(s: &App, ui: &Ui) -> El {
    let p = &s.pipeline;
    let halt = p.halt();
    let mut chain = col()
        .key("chain")
        .w_full()
        .px(20.0)
        .pt(20.0)
        .pb(48.0)
        .child(stage(ui, "IN", p.selected == Sel::Input, input_card(s, ui)))
        .child(joint(ui, 0));
    for (i, step) in p.steps.iter().enumerate() {
        let after_halt = halt.is_some_and(|h| i > h);
        chain = chain
            .child(stage(
                ui,
                &format!("{:02}", i + 1),
                p.selected == Sel::Step(step.id),
                step_card(s, ui, i, step, after_halt),
            ))
            .child(joint(ui, i + 1));
    }
    if p.steps.is_empty() {
        chain = chain
            .child(stage(ui, "··", false, empty_card(ui)))
            .child(joint(ui, 0).key("joint-empty"));
    }
    chain = chain.child(stage(
        ui,
        "OUT",
        p.selected == Sel::Output,
        output_card(s, ui),
    ));
    col()
        .key("flow")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .scroll_margin(24.0)
        .child(chain)
}

/// One stage: its label on the spine, the spine's line running on below
/// it, and its card.
fn stage(ui: &Ui, label: &str, selected: bool, card: El) -> El {
    let l = &ui.look;
    row()
        .w_full()
        .items_stretch()
        .child(
            col()
                .w(SPINE)
                .items_center()
                .child(
                    row().h(HEAD).w(SPINE - 10.0).center().mr(10.0).child(
                        text(label)
                            .font(theme::DIGITS)
                            .color(if selected { l.ink } else { l.ink3 })
                            .nowrap(),
                    ),
                )
                .child(el().w(1.0).mr(10.0).grow(1.0).fill(l.rule)),
        )
        .child(card.grow(1.0).min_w(0.0))
}

/// The gap between two stages: the spine, and on it the button that adds a
/// step right here.
fn joint(ui: &Ui, at: usize) -> El {
    let l = &ui.look;
    let line = || el().w(1.0).grow(1.0).fill(l.rule);
    row().key(format!("joint-{at}")).h(30.0).w_full().child(
        col()
            .w(SPINE - 10.0)
            .items_center()
            .child(line())
            .child(
                el().key(format!("add-{at}"))
                    .role("button")
                    .label("Add a step here")
                    .help("Add a step here")
                    .focusable(true)
                    .cursor(Cursor::Pointer)
                    .size(18.0, 18.0)
                    .center()
                    .fill(l.paper)
                    .border(1.0, l.rule)
                    .hover_fill(l.ink)
                    .hover_group()
                    .on_press(move |s: &mut App, tx: &mut Tx| palette::open_at(s, Some(at), tx))
                    .child(ui.tex.glyph(art::PLUS, 1.0, l.ink2).group_opacity(1.0, 0.0))
                    .child(
                        ui.tex
                            .glyph(art::PLUS, 1.0, l.paper)
                            .absolute(4.0, 4.0)
                            .group_opacity(0.0, 1.0),
                    ),
            )
            .child(line()),
    )
}

/// The colours for a header drawn inverted (ink fill, paper text).
fn inverted(l: &Look) -> Look {
    Look {
        ink: l.paper,
        ink2: l.paper.alpha(0.75),
        ink3: l.paper.alpha(0.5),
        hover: l.paper.alpha(0.14),
        press: l.paper.alpha(0.24),
        ..*l
    }
}

/// A card's frame: header, body rows, in a lined box. Pressing the header
/// selects the stage.
fn card(ui: &Ui, key: String, sel: Sel, selected: bool, edge: Color, head: Vec<El>) -> El {
    let l = &ui.look;
    col()
        .key(key.clone())
        .fill(l.panel)
        .border(1.0, if selected { l.ink } else { edge })
        .child(
            row()
                .key(format!("{key}-head"))
                .role("button")
                .label("Show this stage in the inspector")
                .cursor(Cursor::Pointer)
                .h(HEAD)
                .pl(12.0)
                .pr(6.0)
                .gap(10.0)
                .items_center()
                .fill(if selected { l.ink } else { Color::TRANSPARENT })
                .hover(if selected {
                    Color::TRANSPARENT
                } else {
                    l.hover
                })
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.pipeline.selected = sel;
                    tx.instant();
                })
                .children(head),
        )
}

/// The strip and the numbers under a stage's data.
fn meter(ui: &Ui, strip: Option<&Pixels>, summary: &Summary, note: String) -> El {
    let l = &ui.look;
    let mut r = row().h(tex::STRIP_H).gap(12.0).items_center();
    r = match strip {
        Some(px) => r.child(
            el().size(tex::STRIP_W, tex::STRIP_H)
                .fill(l.ink.alpha(0.05))
                .child(tex::strip_el(px, l.ink)),
        ),
        None => r.child(
            el().size(tex::STRIP_W, tex::STRIP_H)
                .fill(l.ink.alpha(0.05)),
        ),
    };
    r.child(caps_in(format::bytes(summary.bytes as u64), l.ink2))
        .child(spacer())
        .child(caps(ui, note))
}

/// The start of a stage's data, on `lines` lines.
fn preview(ui: &Ui, summary: &Summary, lines: usize) -> El {
    let l = &ui.look;
    let t = if summary.preview.is_empty() {
        text("empty").font(theme::MONO_SMALL).color(l.ink3)
    } else {
        text(summary.preview.as_str())
            .font(theme::MONO_SMALL)
            .color(l.ink2)
    };
    if lines > 1 {
        t.wrap_anywhere().max_lines(lines)
    } else {
        t.truncate()
    }
}

/// A band of dither with a caps tag and a line of text: errors, pauses and
/// the other things a stage says instead of showing data.
fn banner(ui: &Ui, tag: &str, body: &str, strong: bool, action: Option<El>) -> El {
    let l = &ui.look;
    let ink = if strong { l.accent } else { l.ink2 };
    let mut r = row()
        .px(12.0)
        .py(10.0)
        .gap(12.0)
        .items_start()
        .child(
            row()
                .h(16.0)
                .px(5.0)
                .center()
                .fill(ink)
                .child(caps_in(tag, if strong { Color::BLACK } else { l.paper })),
        )
        .child(
            text(body)
                .font(theme::MONO_SMALL)
                .color(if strong { l.ink } else { l.ink2 })
                .wrap()
                .grow(1.0)
                .shrink()
                .selectable(true),
        );
    if let Some(a) = action {
        r = r.child(a);
    }
    col()
        .child(
            ui.tex
                .shade(if strong { 0.5 } else { 0.25 }, ink)
                .w_full()
                .h(2.0 * tex::CELL),
        )
        .child(r)
}

fn input_card(s: &App, ui: &Ui) -> El {
    let p = &s.pipeline;
    let l = &ui.look;
    let selected = p.selected == Sel::Input;
    let h = if selected { inverted(l) } else { *l };
    let hu = Ui { look: h, ..*ui };
    let has_input = p.input_file.is_some() || !p.input.text.is_empty();
    let mut head = vec![
        text("Input").font(theme::NAME).color(h.ink).nowrap(),
        caps_in(
            match &p.input_file {
                Some(_) => "file",
                None => "typed",
            },
            h.ink3,
        ),
        spacer(),
        head_button(&hu, "open-file", "Open file")
            .help("Use a file as the input  ⌘O")
            .on_press(app::open_file),
    ];
    if has_input {
        head.push(
            head_button(&hu, "clear-input", "Clear").on_press(|s: &mut App, tx: &mut Tx| {
                s.pipeline.clear_input();
                tx.instant();
            }),
        );
    }
    let body = match &p.input_file {
        Some(f) => file_body(ui, f),
        None => auto_grow(
            text_input(&p.input, theme::MONO)
                .key("input")
                .label("Input")
                .w_full()
                .px(12.0)
                .py(10.0)
                .color(l.ink)
                .caret(l.accent, l.selection)
                .no_focus_ring()
                .wrap_anywhere()
                .return_inserts_newline(true)
                .placeholder("Type or paste input, or drop a file on the window", l.ink3)
                .on_edit(|s: &mut App| &mut s.pipeline.input)
                .on_input_change(|s: &mut App, _: &mut Tx| s.pipeline.input_changed()),
            3,
            10,
        )
        .w_full(),
    };
    card(ui, "stage-input".into(), Sel::Input, selected, l.rule, head)
        .child(body)
        .child(el().h(1.0).w_full().fill(l.line))
        .child(
            // Until the next bake reads the input, these numbers are the
            // old input's.
            col()
                .px(12.0)
                .py(9.0)
                .opacity(if p.input_dish.is_none() { 0.45 } else { 1.0 })
                .child(meter(
                    ui,
                    Some(&p.input_strip),
                    &p.input_summary,
                    lines(p.input_summary.lines),
                )),
        )
}

/// A text button for a card's header, drawn in the header's colours.
fn head_button(ui: &Ui, key: impl Into<String>, label: &str) -> El {
    let l = &ui.look;
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(24.0)
        .px(8.0)
        .center()
        .hover(l.hover)
        .press(l.press)
        .child(caps_in(label, l.ink2).a11y_hidden())
}

fn file_body(ui: &Ui, f: &InputFile) -> El {
    let l = &ui.look;
    row()
        .px(12.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .child(
            ui.tex
                .shade(0.5, l.ink)
                .size(16.0 * tex::CELL, 16.0 * tex::CELL),
        )
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(f.name.as_str())
                        .font(theme::NAME)
                        .color(l.ink)
                        .truncate(),
                )
                .child(
                    text(format!(
                        "{}, used as they are",
                        format::bytes(f.bytes.len() as u64)
                    ))
                    .font(theme::SMALL)
                    .color(l.ink2),
                ),
        )
        .child(
            widgets::button(ui, "type-input", "Type instead", false).on_press(
                |s: &mut App, tx: &mut Tx| {
                    s.pipeline.type_input();
                    tx.instant();
                },
            ),
        )
}

fn step_card(s: &App, ui: &Ui, i: usize, view: &StepView, after_halt: bool) -> El {
    let p = &s.pipeline;
    let l = &ui.look;
    let id = view.id;
    let step = &view.step;
    let selected = p.selected == Sel::Step(id);
    let failed = matches!(
        view.out.as_ref().map(|o| &o.outcome),
        Some(Outcome::Failed(_))
    );
    let h = if selected { inverted(l) } else { *l };
    let hu = Ui { look: h, ..*ui };

    let last = i + 1 == p.steps.len();
    let head = vec![
        text(step.op.name)
            .font(theme::NAME)
            .color(if step.disabled { h.ink3 } else { h.ink })
            .truncate(),
        caps_in(step.op.category, h.ink3),
        spacer(),
        widgets::icon_button(
            &hu,
            format!("bp-{id}"),
            if step.breakpoint { art::DOT } else { art::RING },
            if step.breakpoint {
                "Remove breakpoint"
            } else {
                "Pause before this step"
            },
            step.breakpoint,
            Some(if selected { h.ink } else { l.accent }),
        )
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.pipeline.toggle_breakpoint(id);
            tx.instant();
        }),
        widgets::icon_button(
            &hu,
            format!("power-{id}"),
            art::POWER,
            if step.disabled {
                "Enable step"
            } else {
                "Disable step"
            },
            !step.disabled,
            None,
        )
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.pipeline.toggle_disabled(id);
            tx.instant();
        }),
        widgets::icon_button(&hu, format!("up-{id}"), art::UP, "Move up", i > 0, None).on_press(
            move |s: &mut App, tx: &mut Tx| {
                s.pipeline.nudge(id, -1);
                tx.scroll_into_view(format!("step-{id}"));
            },
        ),
        widgets::icon_button(
            &hu,
            format!("down-{id}"),
            art::DOWN,
            "Move down",
            !last,
            None,
        )
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.pipeline.nudge(id, 1);
            tx.scroll_into_view(format!("step-{id}"));
        }),
        widgets::icon_button(
            &hu,
            format!("rm-{id}"),
            art::CLOSE,
            "Remove step",
            true,
            None,
        )
        .on_press(move |s: &mut App, tx: &mut Tx| {
            s.pipeline.remove(id);
            tx.instant();
        }),
    ];
    let edge = if failed { l.accent } else { l.rule };
    let mut c = card(
        ui,
        format!("step-{id}"),
        Sel::Step(id),
        selected,
        edge,
        head,
    )
    // Drag a step by its header onto another to move it before that one.
    .drag_payload(StepDrag(id))
    .on_payload_drop_as(move |s: &mut App, d: &StepDrag, _, _: &mut Tx| {
        s.pipeline.move_before(d.0, Some(id));
    });
    if let Some(a) = args::view(ui, view) {
        c = c.child(a);
    }
    c = c.child(el().h(1.0).w_full().fill(l.line));

    let stale = p.is_stale(i) && !p.baking;
    let foot = match &view.out {
        _ if step.disabled => banner(
            ui,
            "off",
            "Skipped: its input passes straight through.",
            false,
            None,
        ),
        Some(StageOut {
            outcome: Outcome::Failed(message),
            ..
        }) => banner(
            ui,
            "error",
            message,
            true,
            Some(
                widgets::button(ui, format!("disable-{id}"), "Disable step", false).on_press(
                    move |s: &mut App, tx: &mut Tx| {
                        s.pipeline.toggle_disabled(id);
                        tx.instant();
                    },
                ),
            ),
        ),
        Some(StageOut {
            outcome: Outcome::Paused,
            ..
        }) => banner(
            ui,
            "paused",
            "Stopped at this breakpoint. Press Step to run on.",
            true,
            Some(
                widgets::button(ui, format!("resume-{id}"), "Step", true)
                    .help("Run the rest of the chain")
                    .on_press(|s: &mut App, _: &mut Tx| s.pipeline.step_past_breakpoint()),
            ),
        ),
        Some(out) => {
            let before = match i {
                0 => p.input_summary.bytes,
                _ => p.passed_summary(i - 1).map_or(0, |s| s.bytes),
            };
            let note = format!(
                "{} · {}",
                delta(before, out.summary.bytes),
                widgets::duration(out.took)
            );
            col()
                .px(12.0)
                .py(9.0)
                .gap(8.0)
                .opacity(if stale { 0.45 } else { 1.0 })
                .child(meter(ui, view.strip.as_ref(), &out.summary, note))
                .child(preview(ui, &out.summary, 1))
        }
        None if after_halt => banner(
            ui,
            "not run",
            "The chain stopped before this step.",
            false,
            None,
        ),
        None => banner(
            ui,
            "waiting",
            if p.auto_bake {
                "Baking…"
            } else {
                "Not baked yet. Press Bake."
            },
            false,
            None,
        ),
    };
    c = c.child(foot);
    if step.disabled || after_halt {
        c = c.opacity(0.55);
    }
    c
}

/// `1 line`, `1,204 lines`.
fn lines(n: usize) -> String {
    format!("{} {}", thousands(n), if n == 1 { "line" } else { "lines" })
}

/// A step being dragged to a new place, by its id.
struct StepDrag(u64);

/// How a step changed the size: `+33%`, `−50%`, `×4.0`.
fn delta(before: usize, after: usize) -> String {
    if before == 0 || after == 0 {
        return format!("{} B", thousands(after));
    }
    let ratio = after as f64 / before as f64;
    if ratio >= 2.0 {
        format!("×{ratio:.1}")
    } else if after >= before {
        format!("+{:.0}%", (ratio - 1.0) * 100.0)
    } else {
        format!("−{:.0}%", (1.0 - ratio) * 100.0)
    }
}

/// Shown between input and output while there are no steps.
fn empty_card(ui: &Ui) -> El {
    let l = &ui.look;
    row()
        .key("empty")
        .role("button")
        .label("Add an operation")
        .cursor(Cursor::Pointer)
        .h(92.0)
        .border(1.0, l.rule)
        .border_dash(4.0, 4.0)
        .hover(l.hover)
        .on_press(|s: &mut App, tx: &mut Tx| palette::open_at(s, Some(0), tx))
        .child(
            ui.tex
                .ramp(tex::RAMP_SPAN / 2.0, l.ink.alpha(0.55))
                .w(tex::RAMP_SPAN / 2.0)
                .h_full(),
        )
        .child(
            col()
                .absolute(20.0, 0.0)
                .h_full()
                .justify_center()
                .gap(6.0)
                .child(
                    row().gap(8.0).items_center().child(
                        row()
                            .px(6.0)
                            .h(22.0)
                            .center()
                            .fill(l.paper)
                            .child(text("No steps yet").font(theme::NAME).color(l.ink).nowrap()),
                    ),
                )
                .child(
                    row()
                        .gap(8.0)
                        .px(6.0)
                        .h(20.0)
                        .items_center()
                        .fill(l.paper)
                        .child(
                            text("Add an operation to change the input")
                                .font(theme::SMALL)
                                .color(l.ink2)
                                .nowrap(),
                        )
                        .child(widgets::keycap(ui, "⌘K", false)),
                ),
        )
}

fn output_card(s: &App, ui: &Ui) -> El {
    let p = &s.pipeline;
    let l = &ui.look;
    let selected = p.selected == Sel::Output;
    let h = if selected { inverted(l) } else { *l };
    let hu = Ui { look: h, ..*ui };
    let out = p.output();
    let has = matches!(out, Output::Data(d, _) if !d.is_empty());
    let mut head = vec![
        text("Output").font(theme::NAME).color(h.ink).nowrap(),
        spacer(),
    ];
    if has {
        head.push(
            head_button(&hu, "to-input", "Use as input")
                .help("Replace the input with this output")
                .on_press(output_to_input),
        );
        head.push(
            head_button(&hu, "save-output", "Save")
                .on_press(|s: &mut App, tx: &mut Tx| save(s, Sel::Output, tx)),
        );
        head.push(
            head_button(&hu, "copy-output", "Copy")
                .on_press(|s: &mut App, tx: &mut Tx| copy(s, Sel::Output, tx)),
        );
    }
    let failed = matches!(out, Output::Failed { .. });
    let edge = if failed { l.accent } else { l.rule };
    let stale = p.has_unbaked_changes();
    let body = match out {
        Output::Data(_, summary) => col()
            .px(12.0)
            .py(10.0)
            .gap(10.0)
            .opacity(if stale { 0.45 } else { 1.0 })
            .child(preview(ui, summary, 4))
            .child(meter(
                ui,
                p.steps
                    .iter()
                    .rev()
                    .find_map(|s| s.strip.as_ref())
                    .or(Some(&p.input_strip)),
                summary,
                lines(summary.lines),
            )),
        Output::Failed { step, .. } => banner(
            ui,
            "stopped",
            &format!(
                "Step {:02}, {}, failed. Its error is on the step.",
                step + 1,
                p.steps[step].step.op.name
            ),
            true,
            Some(show_step(ui, p, step)),
        ),
        Output::Paused { step } => banner(
            ui,
            "paused",
            &format!(
                "Paused before step {:02}, {}.",
                step + 1,
                p.steps[step].step.op.name
            ),
            true,
            Some(show_step(ui, p, step)),
        ),
        Output::Pending => banner(
            ui,
            "waiting",
            if p.auto_bake {
                "Baking…"
            } else {
                "Not baked yet. Press Bake."
            },
            false,
            None,
        ),
    };
    card(ui, "stage-output".into(), Sel::Output, selected, edge, head).child(body)
}

/// Scrolls the chain to a step and selects it.
fn show_step(ui: &Ui, p: &Pipeline, step: usize) -> El {
    let id = p.steps[step].id;
    widgets::button(ui, "show-step", "Show step", false).on_press(
        move |s: &mut App, tx: &mut Tx| {
            s.pipeline.selected = Sel::Step(id);
            tx.scroll_into_view(format!("step-{id}"));
        },
    )
}

// ---- the inspector -----------------------------------------------------------

fn viewer(s: &mut App) -> &mut Viewer {
    &mut s.pipeline.viewer
}

fn inspect(s: &App, ui: &Ui, width: f32) -> El {
    let p = &s.pipeline;
    let sel = p.selected;
    let waiting = if p.auto_bake {
        "It will show here when the bake is done."
    } else {
        "Press Bake to run the chain."
    };
    let none = |tag: String, title: String, message: (bool, String, String)| Subject {
        tag,
        title,
        dish: None,
        summary: None,
        message: Some(message),
        took: None,
    };
    let subject = match sel {
        Sel::Input => Subject {
            tag: "Input".into(),
            title: match &p.input_file {
                Some(f) => f.name.clone(),
                None => "Typed text".into(),
            },
            dish: p.input_dish.as_ref(),
            summary: Some(&p.input_summary),
            message: None,
            took: None,
        },
        Sel::Step(id) => match p.index_of(id) {
            None => none(
                "Step".into(),
                "Gone".into(),
                (false, "This step was removed".into(), String::new()),
            ),
            Some(i) => {
                let view = &p.steps[i];
                let tag = format!("Step {:02}", i + 1);
                let title = view.step.op.name.to_string();
                match &view.out {
                    Some(o) => match &o.outcome {
                        Outcome::Ran => Subject {
                            tag,
                            title,
                            dish: o.dish.as_ref(),
                            summary: Some(&o.summary),
                            message: None,
                            took: Some(o.took),
                        },
                        Outcome::Skipped => none(
                            tag,
                            title,
                            (
                                false,
                                "This step is off".into(),
                                "Its input passes straight through to the next step.".into(),
                            ),
                        ),
                        Outcome::Failed(m) => {
                            none(tag, title, (true, "This step failed".into(), m.clone()))
                        }
                        Outcome::Paused => none(
                            tag,
                            title,
                            (
                                false,
                                "Paused before this step".into(),
                                "It has a breakpoint. Press Step to run on.".into(),
                            ),
                        ),
                    },
                    None => none(tag, title, (false, "No data yet".into(), waiting.into())),
                }
            }
        },
        Sel::Output => match p.output() {
            Output::Data(dish, summary) => Subject {
                tag: "Output".into(),
                title: "Result".into(),
                dish: Some(dish),
                summary: Some(summary),
                message: None,
                took: p.last_took,
            },
            Output::Failed { step, message } => none(
                "Output".into(),
                "Stopped".into(),
                (
                    true,
                    format!(
                        "Step {:02}, {}, failed",
                        step + 1,
                        p.steps[step].step.op.name
                    ),
                    message.to_string(),
                ),
            ),
            Output::Paused { step } => none(
                "Output".into(),
                "Paused".into(),
                (
                    false,
                    format!("Paused before step {:02}", step + 1),
                    "Press Step to run the rest of the chain.".into(),
                ),
            ),
            Output::Pending => none(
                "Output".into(),
                "Result".into(),
                (false, "No output yet".into(), waiting.into()),
            ),
        },
    };
    let has = subject.dish.is_some_and(|d| !d.is_empty());
    let actions = if has {
        vec![
            widgets::button(ui, "inspect-save", "Save", false)
                .help("Save all of this stage's data")
                .on_press(move |s: &mut App, tx: &mut Tx| save(s, sel, tx)),
            widgets::button(ui, "inspect-copy", "Copy", false)
                .help("Copy all of this stage's data")
                .on_press(move |s: &mut App, tx: &mut Tx| copy(s, sel, tx)),
        ]
    } else {
        vec![]
    };
    inspector::view(ui, &p.viewer, &subject, width, viewer, actions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_changes_read_as_a_ratio() {
        assert_eq!(delta(100, 133), "+33%");
        assert_eq!(delta(100, 50), "−50%");
        assert_eq!(delta(100, 400), "×4.0");
        assert_eq!(delta(100, 100), "+0%");
        assert_eq!(delta(0, 12), "12 B");
    }

    #[test]
    fn the_inspector_keeps_to_its_bounds() {
        assert_eq!(inspector_w(960.0), 340.0);
        assert_eq!(inspector_w(4000.0), 640.0);
        assert!(inspector_w(1360.0) > 400.0);
    }
}
