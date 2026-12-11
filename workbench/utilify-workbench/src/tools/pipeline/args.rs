//! A step's argument controls, one per [`ArgKind`], laid out as labelled
//! cells that wrap to the card's width.

use super::StepView;
use crate::app::App;
use crate::theme;
use crate::widgets::{self, Ui, caps};
use rune::{El, PopupMenu, TextEdit, Tx, auto_grow, col, edit_access_opt, row, text_input};
use utilify_chef::{ArgKind, ArgValue};

/// The text field of argument `arg` of step `id`, if both still exist.
fn field_of(s: &mut App, id: u64, arg: usize) -> Option<&mut TextEdit> {
    let i = s.pipeline.index_of(id)?;
    s.pipeline.steps[i].fields.get_mut(arg)?.as_mut()
}

/// The arguments of `view` that its selector arguments don't hide, or
/// `None` when there is nothing to show.
pub fn view(ui: &Ui, view: &StepView) -> Option<El> {
    let step = &view.step;
    let hidden: Vec<usize> = step
        .op
        .args
        .iter()
        .zip(&step.args)
        .flat_map(|(spec, value)| spec.hidden_by(value).iter().copied())
        .collect();
    let cells: Vec<El> = (0..step.op.args.len())
        .filter(|i| !hidden.contains(i))
        .filter_map(|i| cell(ui, view, i))
        .collect();
    if cells.is_empty() {
        return None;
    }
    Some(
        row()
            .flex_wrap()
            .px(12.0)
            .pt(8.0)
            .pb(12.0)
            .gap(10.0)
            .items_end()
            .children(cells),
    )
}

/// A pop-up of `options` (id, title) under the control keyed `key`; the
/// pick goes to `set`.
fn menu(
    options: Vec<(String, String)>,
    selected: String,
    key: String,
    set: impl Fn(&mut App, &str) + Clone + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |_: &mut App, tx: &mut Tx| {
        let set = set.clone();
        tx.popup_menu(
            PopupMenu::picker(options.clone(), &selected),
            key.as_str(),
            move |s: &mut App, picked, _| {
                if let Some(id) = picked {
                    set(s, id);
                }
            },
        );
    }
}

fn labelled(ui: &Ui, name: &str, control: El) -> El {
    col().gap(4.0).child(caps(ui, name)).child(control)
}

fn cell(ui: &Ui, view: &StepView, i: usize) -> Option<El> {
    let l = &ui.look;
    let id = view.id;
    let spec = view.step.op.args[i];
    let value = view.step.args.get(i)?;
    let key = format!("arg-{id}-{i}");
    let edit = view.fields.get(i).and_then(Option::as_ref);
    let text_field = |edit: &TextEdit, placeholder: &str| {
        widgets::field(ui, key.clone(), edit, placeholder)
            .label(spec.name)
            .on_edit_opt(edit_access_opt(move |s: &mut App| field_of(s, id, i)))
            .on_input_change(move |s: &mut App, _: &mut Tx| s.pipeline.arg_text_changed(id, i))
    };
    Some(match spec.kind {
        ArgKind::Bool { .. } => {
            let on = matches!(value, ArgValue::Bool(true));
            widgets::check(ui, key, on, spec.name).on_press(move |s: &mut App, tx: &mut Tx| {
                s.pipeline.set_arg(id, i, ArgValue::Bool(!on));
                tx.instant();
            })
        }
        ArgKind::Choice { options, .. } => {
            let current = as_str(value);
            let names = options.iter().map(|o| (o.to_string(), o.to_string()));
            labelled(
                ui,
                spec.name,
                widgets::picker(ui, key.clone(), current, spec.name)
                    .w(width_for(options.iter().copied()))
                    .on_press(menu(
                        names.collect(),
                        current.to_string(),
                        key,
                        move |s: &mut App, pick: &str| {
                            s.pipeline.set_arg(id, i, ArgValue::Str(pick.into()))
                        },
                    )),
            )
        }
        ArgKind::Selector { options, .. } => {
            let current = as_str(value);
            let names = options
                .iter()
                .map(|o| (o.name.to_string(), o.name.to_string()));
            labelled(
                ui,
                spec.name,
                widgets::picker(ui, key.clone(), current, spec.name)
                    .w(width_for(options.iter().map(|o| o.name)))
                    .on_press(menu(
                        names.collect(),
                        current.to_string(),
                        key,
                        move |s: &mut App, pick: &str| {
                            s.pipeline.set_arg(id, i, ArgValue::Str(pick.into()))
                        },
                    )),
            )
        }
        ArgKind::Number { .. } => labelled(ui, spec.name, text_field(edit?, "0").w(96.0)),
        ArgKind::String { .. } | ArgKind::BinaryString { .. } => {
            labelled(ui, spec.name, text_field(edit?, "").w(220.0))
        }
        ArgKind::Editable { options, .. } => {
            // The presets fill the field; what's typed is what's used.
            let current = as_str(value);
            let preset = options.iter().find(|o| o.1 == current).map(|o| o.0);
            let pkey = format!("{key}-preset");
            let names = options
                .iter()
                .enumerate()
                .map(|(n, o)| (n.to_string(), o.0.to_string()));
            let selected = options
                .iter()
                .position(|o| o.1 == current)
                .map(|n| n.to_string())
                .unwrap_or_default();
            labelled(
                ui,
                spec.name,
                row()
                    .gap(-1.0)
                    .child(
                        widgets::picker(ui, pkey.clone(), preset.unwrap_or("Custom"), spec.name)
                            .w(width_for(options.iter().map(|o| o.0)).min(200.0))
                            .on_press(menu(
                                names.collect(),
                                selected,
                                pkey,
                                move |s: &mut App, pick: &str| {
                                    if let Some(o) =
                                        pick.parse::<usize>().ok().and_then(|n| options.get(n))
                                    {
                                        s.pipeline.set_arg(id, i, ArgValue::Str(o.1.into()));
                                    }
                                },
                            )),
                    )
                    .child(text_field(edit?, "").w(150.0)),
            )
        }
        ArgKind::Toggle { formats, .. } => {
            let format = match value {
                ArgValue::Toggle { format, .. } => format.as_str(),
                _ => formats.first().copied().unwrap_or("UTF8"),
            };
            let fkey = format!("{key}-format");
            let names = formats.iter().map(|f| (f.to_string(), f.to_string()));
            labelled(
                ui,
                spec.name,
                row().gap(-1.0).child(text_field(edit?, "").w(200.0)).child(
                    widgets::picker(ui, fkey.clone(), format, "Format")
                        .w(width_for(formats.iter().copied()))
                        .on_press(menu(
                            names.collect(),
                            format.to_string(),
                            fkey,
                            move |s: &mut App, pick: &str| s.pipeline.set_arg_format(id, i, pick),
                        )),
                ),
            )
        }
        ArgKind::Text { .. } => labelled(
            ui,
            spec.name,
            auto_grow(
                text_input(edit?, theme::MONO)
                    .key(key)
                    .label(spec.name)
                    .w_full()
                    .px(8.0)
                    .py(5.0)
                    .color(l.ink)
                    .caret(l.accent, l.selection)
                    .no_focus_ring()
                    .wrap_anywhere()
                    .return_inserts_newline(true)
                    .on_edit_opt(edit_access_opt(move |s: &mut App| field_of(s, id, i)))
                    .on_input_change(move |s: &mut App, _: &mut Tx| {
                        s.pipeline.arg_text_changed(id, i)
                    }),
                2,
                8,
            )
            .w_full()
            .fill(l.well)
            .border(1.0, l.line),
        )
        .w_full(),
    })
}

fn as_str(v: &ArgValue) -> &str {
    match v {
        ArgValue::Str(s) => s,
        _ => "",
    }
}

/// A picker wide enough for its longest option, within reason.
fn width_for<'a>(options: impl Iterator<Item = &'a str>) -> f32 {
    let longest = options.map(|o| o.chars().count()).max().unwrap_or(0);
    (longest as f32 * theme::MONO_ADVANCE + 36.0).clamp(84.0, 240.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickers_fit_their_options() {
        assert_eq!(width_for(["a"].into_iter()), 84.0);
        assert_eq!(width_for(["x".repeat(80).as_str()].into_iter()), 240.0);
        let w = width_for(["A-Za-z0-9+/="].into_iter());
        assert!(w > 120.0 && w < 140.0);
    }
}
