//! The downloads instrument: files fetched over several connections at
//! once, each drawn as a map of the pieces that are in, and zoomed, the
//! list, the presets and the options on top of them.

use super::kit;
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, Undo, full_header, rail_name};
use rune::{
    El, FileDialogOptions, ScrollSpec, TextEdit, Tx, col, el, row, spacer, text, text_input,
};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use utilify_core::dither::Canvas;
use utilify_core::downloads::service::Add;
use utilify_core::downloads::{Download, DownloadSettings, Opt, State, names};
use utilify_core::format;

/// The link field's key, for focus.
pub(super) const LINK: &str = "download-link";

/// The zoomed panel's columns: the list, and the options.
const SIDE_W: f32 = 200.0;
const STEPPER_W: f32 = 112.0;

/// The one the small sizes show: the first that runs, else the first in
/// line.
fn lead(d: &Deck) -> Option<&Download> {
    let list = &d.snap.downloads.list;
    let first = |state| list.iter().find(move |x| x.state == state);
    first(State::Running).or_else(|| first(State::Queued))
}

/// What the elements depend on, leaving out what is drawn live: how far
/// each one is, its speed and the words about them.
pub(super) fn version(d: &Deck, size: Size, h: &mut impl Hasher) {
    let s = &d.snap.downloads;
    d.digest.downloads.hash(h);
    (s.count(State::Running), s.active(), s.list.is_empty()).hash(h);
    match size {
        Size::Tile => lead(d).map(|x| (x.id, &x.name)).hash(h),
        Size::Mini => (lead(d).is_some(), stuck(d)).hash(h),
        Size::Full => {
            for x in &s.list {
                (x.id, &x.name, x.state, &x.error, x.note.is_some()).hash(h);
                (x.connections > 0).hash(h);
                if x.state == State::Done {
                    ended(d, x).hash(h);
                }
            }
        }
    }
}

/// Downloads that failed and wait for someone to look.
fn stuck(d: &Deck) -> usize {
    d.snap.downloads.count(State::Failed)
}

/// Draw what moves at `size`, `w` by `h` points.
pub(super) fn live(d: &Deck, size: Size, w: f32, _h: f32) {
    match size {
        Size::Tile => {
            map_paint(d, "dl/tile/map", lead(d), texels(w - 24.0));
            let (left, right) = tile_caption(d);
            d.texts.set("dl/tile/left", &left);
            d.texts.set("dl/tile/right", &right);
            d.texts.set("dl/tile/pct", &lead_percent(d));
        }
        Size::Mini => {
            map_paint(d, "dl/mini/map", lead(d), texels(w - 16.0));
            d.texts.set("dl/mini/pct", &lead_percent(d));
        }
        Size::Full => {
            d.texts.set("dl/full/about", &about(d));
            let tw = texels(list_width(w));
            for x in &d.snap.downloads.list {
                if x.state == State::Done {
                    continue;
                }
                let id = x.id;
                map_paint(d, &format!("dl/{id}/map"), Some(x), tw);
                d.texts.set(&format!("dl/{id}/pct"), &percent(x));
                d.texts.set(&format!("dl/{id}/caption"), &caption(x));
                d.texts.set(&format!("dl/{id}/speed"), &speed(x));
                d.texts
                    .set(&format!("dl/{id}/more"), x.note.as_deref().unwrap_or(""));
            }
        }
    }
}

pub(super) fn build(d: &Deck, k: &Ink, size: Size, w: f32, h: f32) -> El {
    live(d, size, w, h);
    match size {
        Size::Tile => tile(d, k, w, h),
        Size::Mini => mini(d, k, w),
        Size::Full => full(d, k, w, h),
    }
}

fn texels(w: f32) -> i32 {
    (w / 2.0).floor() as i32
}

fn list_width(w: f32) -> f32 {
    // The panel's padding, and the gaps around the line between the two.
    w - 32.0 - SIDE_W - 25.0
}

/// Rows of texels in a piece map.
const MAP_H: i32 = 5;

/// The file from start to end: solid where it's in, dots where it isn't,
/// and a gap behind each place a connection is writing.
fn map_paint(d: &Deck, id: &str, x: Option<&Download>, tw: i32) {
    let cells: Vec<u8> = x
        .map(|x| x.cells(tw.max(1) as usize))
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c * 16.0).ceil() as u8)
        .collect();
    let size = x.and_then(|x| x.size).unwrap_or(0).max(1) as f64;
    let heads: Vec<i32> = x
        .map(|x| x.heads.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|at| (*at as f64 / size * f64::from(tw)) as i32)
        .collect();
    d.plates.paint(id, tw, MAP_H, (&cells, &heads), |c| {
        map(c, tw, &cells, &heads)
    });
}

fn map(c: &mut Canvas, tw: i32, cells: &[u8], heads: &[i32]) {
    c.shade(0, 0, tw, MAP_H, 0.25);
    for (x, filled) in cells.iter().enumerate().filter(|(_, f)| **f > 0) {
        let x = x as i32;
        if *filled >= 16 {
            c.fill(x, 0, 1, MAP_H);
        } else {
            c.shade(x, 0, 1, MAP_H, 0.4 + 0.5 * f32::from(*filled) / 16.0);
        }
    }
    for &x in heads {
        c.fill(x.min(tw - 1), 0, 1, MAP_H);
        c.set(x + 1, 0, 1, MAP_H, 0);
    }
}

/// `27%`, or how much is in when there's no telling how much there is.
fn percent(x: &Download) -> String {
    match x.fraction() {
        Some(f) => format!("{}%", (f * 100.0).floor()),
        None if x.done > 0 => format::bytes(x.done),
        None => String::new(),
    }
}

/// `1.21 GB of 4.50 GB`.
fn amount(x: &Download) -> String {
    match x.size {
        Some(size) if x.state == State::Done => format::bytes(size),
        Some(size) => format!("{} of {}", format::bytes(x.done), format::bytes(size)),
        None if x.done > 0 => format!("{} so far", format::bytes(x.done)),
        None => String::new(),
    }
}

fn joined(parts: impl IntoIterator<Item = Option<String>>) -> String {
    let parts: Vec<String> = parts
        .into_iter()
        .flatten()
        .filter(|p| !p.is_empty())
        .collect();
    parts.join(" · ")
}

fn caption(x: &Download) -> String {
    match x.state {
        State::Running if x.size.is_none() && x.done == 0 => format!("asking {}", x.host()),
        State::Queued if x.done == 0 => "waiting for its turn".into(),
        _ => amount(x),
    }
}

/// While it runs, `12.3 MB/s · 8× · 4 min left`, with the connections in
/// the middle.
fn speed(x: &Download) -> String {
    match (x.state, x.connections) {
        (State::Running, 1..) => joined([
            Some(format::rate(x.rate)),
            Some(format!("{}×", x.connections)),
            x.eta_secs().map(format::time_left),
        ]),
        _ => String::new(),
    }
}

/// `2 running · 14.2 MB/s`.
fn about(d: &Deck) -> String {
    let s = &d.snap.downloads;
    let (running, queued) = (s.count(State::Running), s.count(State::Queued));
    if s.active() == 0 {
        return match (s.count(State::Paused), stuck(d)) {
            (0, 0) => "Each file over several connections at once".into(),
            (0, f) => format!("{f} failed"),
            (p, 0) => format!("{p} paused"),
            (p, f) => format!("{p} paused · {f} failed"),
        };
    }
    joined([
        Some(format!("{running} running")),
        (queued > 0).then(|| format!("{queued} waiting")),
        Some(format::rate(s.rate())),
    ])
}

fn tile_caption(d: &Deck) -> (String, String) {
    let s = &d.snap.downloads;
    let options = d.snap.download_settings.options();
    match lead(d) {
        Some(x) => {
            let right = match &x.note {
                Some(note) if x.connections == 0 => note.clone(),
                _ => speed(x),
            };
            (caption(x), right)
        }
        None => (
            match (stuck(d), s.count(State::Paused), s.count(State::Done)) {
                (0, 0, 0) => "paste a link to start one".into(),
                (0, 0, n) => format!("{n} finished"),
                (0, p, _) => format!("{p} paused"),
                (f, _, _) => format!("{f} failed"),
            },
            format!("{} connections per file", options.connections),
        ),
    }
}

fn lead_percent(d: &Deck) -> String {
    lead(d).map(percent).unwrap_or_default()
}

/// A line of live text.
fn live_text(d: &Deck, id: &str, style: rune::TextStyle, color: rune::Color) -> El {
    let value = d.texts.get(id);
    d.texts
        .bind(id, &value, text(value.clone()).font(style).color(color))
}

fn map_el(d: &Deck, k: &Ink, id: &str, w: f32, on: bool) -> El {
    d.plates
        .show(id, 2.0, texels(w), MAP_H, if on { k.down } else { k.dim })
}

fn tile(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap.downloads;
    let lead = lead(d);
    let more = s.active().saturating_sub(1);
    let name = match (lead, more) {
        (Some(x), 0) => x.name.clone(),
        (Some(x), n) => format!("{}, and {n} more", x.name),
        (None, _) => String::new(),
    };
    let running = s.count(State::Running) > 0;
    let chip = match lead {
        Some(_) if running => live_text(d, "dl/tile/pct", ty::NUM_STRONG, k.ink),
        Some(_) => kit::chip(k, "waiting", false),
        None if stuck(d) > 0 => kit::chip(k, "failed", true),
        None => kit::chip(k, &d.snap.download_settings.preset, false),
    };
    col()
        .size(w, h)
        .padding(12.0)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .h(11.0)
                .center_y()
                .gap(8.0)
                .child(kit::tag(
                    d,
                    k,
                    Inst::Downloads.cap(),
                    "DOWNLOADS",
                    1.0,
                    false,
                ))
                .child(
                    el().grow(1.0)
                        .min_w(0.0)
                        .child(text(name).font(ty::SMALL).color(k.dim).truncate()),
                )
                .child(chip),
        )
        .child(
            col()
                .gap(4.0)
                .child(map_el(d, k, "dl/tile/map", w - 24.0, running))
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .child(live_text(d, "dl/tile/left", ty::NUM_SMALL, k.dim))
                        .child(spacer())
                        .child(live_text(d, "dl/tile/right", ty::NUM_SMALL, k.faint)),
                ),
        )
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let right = if lead(d).is_none() && stuck(d) > 0 {
        text("!").font(ty::NUM_SMALL).color(k.accent)
    } else {
        live_text(d, "dl/mini/pct", ty::NUM_SMALL, k.dim)
    };
    let running = d.snap.downloads.count(State::Running) > 0;
    col()
        .padding(8.0)
        .gap(5.0)
        .child(
            row()
                .w_full()
                .h(11.0)
                .center_y()
                .child(kit::tag(
                    d,
                    k,
                    Inst::Downloads.cap(),
                    rail_name(Inst::Downloads),
                    1.0,
                    false,
                ))
                .child(spacer())
                .child(right),
        )
        .child(map_el(d, k, "dl/mini/map", w - 16.0, running))
}

/// Opens the panel with the cursor in the link field.
pub(super) fn ask_for_link(d: &mut Deck, tx: &mut Tx) {
    d.show(super::Panel::Downloads);
    d.ui.link.focused = true;
    tx.focus(LINK, false);
}

/// The links in a piece of text, one space between them.
fn links_in(text: &str) -> String {
    let found: Vec<&str> = text
        .split_whitespace()
        .filter(|w| names::parse_url(w).is_ok())
        .collect();
    found.join(" ")
}

/// ⌘V with no field focused: the panel opens with the link filled in, and
/// Return starts it.
pub(super) fn pasted(d: &mut Deck, pasted: &str, tx: &mut Tx) {
    let links = links_in(pasted);
    if links.is_empty() {
        d.toast(tx, "There's no link on the clipboard", None);
        return;
    }
    d.ui.link = TextEdit::new(links);
    d.ui.link_hint = None;
    ask_for_link(d, tx);
}

/// Starts what the link field holds: one link, or several with spaces
/// between.
pub(super) fn start(d: &mut Deck) {
    let links: Result<Vec<String>, String> = match d.ui.link.text.trim() {
        "" => names::parse_url("").map(|u| vec![u]),
        all => all.split_whitespace().map(names::parse_url).collect(),
    };
    match links {
        Err(e) => d.ui.link_hint = Some(e),
        Ok(urls) => {
            d.ui.link.clear();
            d.ui.link_hint = None;
            let adds = urls
                .into_iter()
                .map(|url| Add {
                    url,
                    ..Add::default()
                })
                .collect();
            d.run(move |m| {
                m.add_downloads(adds);
            });
        }
    }
}

fn change(f: impl FnOnce(&mut DownloadSettings) + Clone + Send + 'static) -> kit::Act {
    kit::act(move |d, _| {
        let f = f.clone();
        d.run(move |m| m.update_download_settings(f));
    })
}

/// Pauses, resumes or tries again.
fn order(
    f: impl Fn(&utilify_core::downloads::service::DownloadService) + Copy + Send + 'static,
) -> kit::Act {
    kit::act(move |d, _| d.run(move |m| m.with_downloads(f)))
}

/// `~/Downloads`.
fn short_path(p: &Path) -> String {
    match dirs_home().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn pick_folder(d: &mut Deck, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Save downloads to".into(),
        directory: Some(d.snap.download_settings.folder()),
        confirm_label: Some("Choose".into()),
        ..FileDialogOptions::default()
    };
    // The dialog takes the focus, which would put the deck away.
    crate::hold_open(true);
    tx.open_folder(options, |d: &mut Deck, answer, tx| {
        crate::hold_open(false);
        match answer {
            Ok(Some(dir)) => d.run(move |m| m.update_download_settings(|s| s.dir = Some(dir))),
            Ok(None) => {}
            Err(e) => {
                log::warn!("Choosing a folder failed: {e}");
                d.toast(tx, "The folder dialog didn't open", None);
            }
        }
    });
}

/// A one-line text field in the deck's outline.
fn field(k: &Ink, alarm: bool, input: El) -> El {
    el().grow(1.0)
        .min_w(0.0)
        .h(kit::CONTROL_H)
        .px(7.0)
        .center_y()
        .radius(kit::R_CONTROL)
        .border(1.0, if alarm { k.accent } else { k.line })
        .child(input)
}

/// The link field, and under it where files go or what's wrong with the
/// link.
fn entry(d: &Deck, k: &Ink) -> El {
    let hint = &d.ui.link_hint;
    let input = text_input(&d.ui.link, ty::BODY)
        .key(LINK)
        .label("Link to download")
        .single_line()
        .grow(1.0)
        .color(k.ink)
        .caret(k.ink, k.line)
        .placeholder("Paste a link, or several with spaces between", k.faint)
        .on_edit(|d: &mut Deck| &mut d.ui.link)
        .on_submit(|d: &mut Deck, _: &mut Tx| start(d));
    let folder = short_path(&d.snap.download_settings.folder());
    let under = match hint {
        Some(h) => text(h.clone()).font(ty::SMALL).color(k.accent),
        None => row()
            .gap(6.0)
            .center_y()
            .child(
                text(format!("Saves to {folder}"))
                    .font(ty::SMALL)
                    .color(k.faint)
                    .truncate(),
            )
            .child(
                el().key("download-folder")
                    .role("button")
                    .label("Choose the folder downloads go to")
                    .px(4.0)
                    .radius(2.0)
                    .hover_fill(k.lift)
                    .child(text("CHANGE").font(ty::HEAD).color(k.dim).a11y_hidden())
                    .on_press(pick_folder),
            ),
    };
    col()
        .w_full()
        .gap(5.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .child(field(k, hint.is_some(), input))
                .child(kit::button(
                    k,
                    "download-start",
                    "Download",
                    true,
                    Some(kit::act(|d, _| start(d))),
                )),
        )
        .child(el().h(14.0).w_full().child(under))
}

/// When a finished one ended, in words that don't count seconds.
fn ended(d: &Deck, x: &Download) -> String {
    let now = d
        .snap
        .downloads_at
        .saturating_sub(x.finished.unwrap_or(d.snap.downloads_at));
    match now {
        0..60 => "just now".into(),
        s => format!("{} ago", format::span(s)),
    }
}

/// Takes one off the list; the toast's Undo brings it back.
fn remove(id: u64, name: &str, done: bool) -> kit::Act {
    let name = super::logic::short(name);
    kit::act(move |d, tx| {
        d.run(move |m| m.with_downloads(|s| s.remove(id)));
        let what = if done { "Cleared" } else { "Cancelled" };
        d.toast(tx, format!("{what} {name}"), Some(Undo::Download(id)));
    })
}

/// A finished file: its name, and the way to it.
fn finished(d: &Deck, k: &Ink, x: &Download) -> El {
    let path = x.path();
    let id = x.id;
    row()
        .key(format!("download-{id}"))
        .w_full()
        .h(30.0)
        .gap(6.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(text(x.name.clone()).font(ty::BODY).color(k.ink).truncate())
                .child(
                    text(format!("{} · {}", amount(x), ended(d, x)))
                        .font(ty::NUM_SMALL)
                        .color(k.faint)
                        .truncate(),
                ),
        )
        .child(kit::button(
            k,
            &format!("download-show-{id}"),
            "Show",
            false,
            Some(kit::act(move |d, tx| {
                if !path.exists() {
                    d.toast(tx, "The file isn't there any more", None);
                } else if let Err(e) = tx.reveal_path(&path) {
                    log::warn!("Showing a download failed: {e}");
                }
            })),
        ))
        .child(kit::button(
            k,
            &format!("download-clear-{id}"),
            "Clear",
            false,
            Some(remove(id, &x.name, true)),
        ))
}

/// One still to finish: its name, the map, where it is and what can be
/// done.
fn unfinished(d: &Deck, k: &Ink, x: &Download, w: f32) -> El {
    let id = x.id;
    let state = match x.state {
        State::Queued => kit::chip(k, "waiting", false),
        State::Paused => kit::chip(k, "paused", false),
        State::Failed => kit::chip(k, "failed", true),
        _ => live_text(d, &format!("dl/{id}/pct"), ty::NUM_STRONG, k.ink),
    };
    let action = match x.state {
        State::Paused => ("Resume", order(move |s| s.resume(Some(id)))),
        State::Failed => ("Try again", order(move |s| s.resume(Some(id)))),
        _ => ("Pause", order(move |s| s.pause(Some(id)))),
    };
    let line = |part: &str, color| live_text(d, &format!("dl/{id}/{part}"), ty::NUM_SMALL, color);
    let mut out = col()
        .key(format!("download-{id}"))
        .w(w)
        .gap(6.0)
        .child(
            row()
                .w_full()
                .h(16.0)
                .gap(10.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        text(x.name.clone())
                            .font(ty::STRONG)
                            .color(k.ink)
                            .truncate(),
                    ),
                )
                .child(state),
        )
        .child(map_el(
            d,
            k,
            &format!("dl/{id}/map"),
            w,
            x.state == State::Running,
        ))
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(line("caption", k.dim))
                        .child(line("speed", k.faint)),
                )
                .child(kit::button(
                    k,
                    &format!("download-go-{id}"),
                    action.0,
                    false,
                    Some(action.1),
                ))
                .child(kit::button(
                    k,
                    &format!("download-cancel-{id}"),
                    "Cancel",
                    false,
                    Some(remove(id, &x.name, false)),
                )),
        );
    // Why it failed, or what's odd while it runs.
    if let Some(e) = &x.error {
        out = out.child(text(e.clone()).font(ty::SMALL).color(k.accent).w(w).wrap());
    } else if x.note.is_some() {
        let id = format!("dl/{id}/more");
        out = out.child(live_text(d, &id, ty::SMALL, k.faint).w(w).wrap());
    }
    out
}

/// A quiet button in a heading.
fn aside(k: &Ink, key: &str, label: &str, a: kit::Act) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .px(4.0)
        .radius(2.0)
        .hover_fill(k.lift)
        .child(
            text(label.to_uppercase())
                .font(ty::HEAD)
                .color(k.dim)
                .a11y_hidden(),
        )
        .on_press(move |d: &mut Deck, tx: &mut Tx| a(d, tx))
}

fn list(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap.downloads;
    let mut tools = row().gap(4.0);
    if s.active() > 1 {
        tools = tools.child(aside(
            k,
            "downloads-pause",
            "Pause all",
            order(|s| s.pause(None)),
        ));
    }
    if s.count(State::Paused) > 1 {
        tools = tools.child(aside(
            k,
            "downloads-resume",
            "Resume all",
            order(|s| s.resume(None)),
        ));
    }
    if s.count(State::Done) > 1 {
        tools = tools.child(aside(
            k,
            "downloads-clear",
            "Clear finished",
            order(|s| s.clear_done()),
        ));
    }
    let mut out = col().w(w).gap(10.0).child(kit::head_row(k, "Files", tools));
    if s.list.is_empty() {
        return out.child(kit::empty(
            d,
            k,
            "downloads",
            w,
            150.0,
            "Nothing here yet",
            "Copy a link and press ⌘V anywhere in the deck, then Return.",
        ));
    }
    for (i, x) in s.list.iter().enumerate() {
        if i > 0 {
            out = out.child(kit::rule(k));
        }
        out = out.child(match x.state {
            State::Done => finished(d, k, x),
            _ => unfinished(d, k, x, w),
        });
    }
    out
}

/// The presets two to a row, the one in use inverted. One with changes on
/// top has a plus after its name.
fn presets(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap.download_settings;
    let all: Vec<&str> = s.names().collect();
    let mut grid = col().w(w).gap(4.0);
    for (r, pair) in all.chunks(2).enumerate() {
        let mut line = row().w_full().gap(4.0);
        for (c, name) in pair.iter().enumerate() {
            let chosen = s.preset == *name;
            let label = match s.changed(name) {
                0 => name.to_string(),
                _ => format!("{name} +"),
            };
            let mut b = el()
                .key(format!("download-preset-{}", r * 2 + c))
                .role("button")
                .label(match s.changed(name) {
                    0 => name.to_string(),
                    n => format!("{name}, {n} changed"),
                })
                .checked(chosen)
                .w((w - 4.0) / 2.0)
                .h(kit::CONTROL_H)
                .px(6.0)
                .center()
                .radius(kit::R_CONTROL)
                .border(1.0, if chosen { k.ink } else { k.line })
                .fill(if chosen { k.ink } else { k.face })
                .child(
                    text(label.to_uppercase())
                        .font(ty::KEY)
                        .color(if chosen { k.ground } else { k.ink })
                        .truncate()
                        .a11y_hidden(),
                );
            if !chosen {
                let name = name.to_string();
                let a = change(move |s| {
                    s.choose(&name);
                });
                b = b
                    .hover_fill(k.lift)
                    .on_press(move |d: &mut Deck, tx: &mut Tx| a(d, tx));
            }
            line = line.child(b);
        }
        grid = grid.child(line);
    }
    grid
}

/// One option: its name, what the preset says if that's been changed, and
/// a stepper.
fn option(d: &Deck, k: &Ink, opt: Opt) -> El {
    let s = &d.snap.download_settings;
    let value = s.options().get(opt);
    let changed = s.is_changed(opt);
    let step = |up| {
        opt.step(value, up)
            .map(|to| change(move |s: &mut DownloadSettings| s.set(opt, to)))
    };
    let name = match opt {
        Opt::Connections => "Connections",
        Opt::Limit => "Speed limit",
        other => other.label(),
    };
    let mut words = col().grow(1.0).min_w(0.0).child(
        text(name)
            .font(ty::SMALL)
            .color(if changed { k.ink } else { k.dim })
            .truncate(),
    );
    if changed {
        let was = opt.show(s.original(&s.preset).get(opt));
        words = words.child(
            text(format!("was {was}"))
                .font(ty::NUM_SMALL)
                .color(k.dim)
                .truncate(),
        );
    }
    row()
        .w_full()
        .h(26.0)
        .gap(6.0)
        .center_y()
        .child(words)
        .child(kit::stepper(
            k,
            &format!("download-{}", opt.key()),
            &opt.show(value),
            STEPPER_W,
            false,
            step(false),
            step(true),
        ))
}

/// Saves the options in force under the typed name, or with none typed,
/// into the saved preset in use.
pub(super) fn save_preset(d: &mut Deck) {
    let s = &d.snap.download_settings;
    let typed = d.ui.download_preset.text.trim().to_string();
    let name = if typed.is_empty() && !DownloadSettings::is_built_in(&s.preset) {
        s.preset.clone()
    } else {
        typed
    };
    if !s.clone().save_preset(&name) {
        d.ui.download_hint = Some(DownloadSettings::preset_name_problem(&name));
        return;
    }
    d.ui.download_preset.clear();
    d.ui.download_hint = None;
    d.run(move |m| {
        m.update_download_settings(|s| {
            s.save_preset(&name);
        })
    });
}

fn options(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap.download_settings;
    let changed = s.changed(&s.preset) > 0;
    let mine = !DownloadSettings::is_built_in(&s.preset);
    let reset = if changed {
        aside(k, "download-reset", "Reset", change(|s| s.reset()))
    } else {
        el()
    };
    let mut rows = col().w(w).gap(2.0);
    for opt in Opt::ALL {
        rows = rows.child(option(d, k, opt));
    }
    let mut out = col()
        .w(w)
        .gap(8.0)
        .child(kit::head(k, "Preset"))
        .child(presets(d, k, w))
        .child(el().h(2.0))
        .child(kit::head_row(k, "Options", reset))
        .child(rows);
    if changed {
        let input = text_input(&d.ui.download_preset, ty::BODY)
            .key("download-preset-name")
            .label("Name for a new preset")
            .single_line()
            .grow(1.0)
            .color(k.ink)
            .caret(k.ink, k.line)
            .placeholder(
                if mine {
                    s.preset.as_str()
                } else {
                    "New preset"
                },
                k.faint,
            )
            .on_edit(|d: &mut Deck| &mut d.ui.download_preset)
            .on_submit(|d: &mut Deck, _: &mut Tx| save_preset(d));
        out = out.child(
            row()
                .w_full()
                .gap(6.0)
                .child(field(k, d.ui.download_hint.is_some(), input))
                .child(kit::button(
                    k,
                    "download-preset-save",
                    "Save",
                    true,
                    Some(kit::act(|d, _| save_preset(d))),
                )),
        );
        if let Some(h) = &d.ui.download_hint {
            out = out.child(text(h.clone()).font(ty::SMALL).color(k.accent).wrap());
        }
    }
    if mine {
        out = out.child(row().child(kit::button(
            k,
            "download-preset-delete",
            "Delete preset",
            false,
            Some(kit::act(|d, tx| {
                let before = d.snap.download_settings.clone();
                let name = before.preset.clone();
                let gone = name.clone();
                d.run(move |m| {
                    m.update_download_settings(|s| {
                        s.delete_preset(&gone);
                    })
                });
                d.toast(
                    tx,
                    format!("Deleted \"{name}\""),
                    Some(Undo::Downloads(Box::new(before))),
                );
            })),
        )));
    }
    out.child(kit::rule(k)).child(kit::switch_row(
        d,
        k,
        "notify-download",
        "Notify when done",
        Some("While the deck is closed".into()),
        d.snap.settings.notify_download,
        d.snap.settings.notify_enabled,
        |s| s.notify_download = !s.notify_download,
    ))
}

fn full(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let list_w = list_width(w);
    let scroll = |key: &str, w: f32, content: El| {
        col()
            .key(key)
            .w(w + 8.0)
            .h_full()
            .min_h(0.0)
            .pr(8.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(10.0)
            .child(content)
    };
    col()
        .size(w, h)
        .padding(16.0)
        .gap(12.0)
        .child(full_header(
            d,
            k,
            Inst::Downloads.cap(),
            "DOWNLOADS",
            live_text(d, "dl/full/about", ty::SMALL, k.dim),
        ))
        .child(entry(d, k))
        .child(kit::rule(k))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(8.0)
                .child(scroll("downloads-list", list_w, list(d, k, list_w)))
                .child(el().w(1.0).h_full().fill(k.rule))
                .child(scroll("downloads-options", SIDE_W, options(d, k, SIDE_W))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_picked_out_of_pasted_text() {
        assert_eq!(links_in(" https://a.com/x \n"), "https://a.com/x");
        assert_eq!(
            links_in("see https://a.com/x and\nhttp://b.org/y, ok"),
            "https://a.com/x http://b.org/y,"
        );
        assert_eq!(links_in("nothing to see"), "");
    }

    #[test]
    fn words_about_a_download() {
        let mut x = Download {
            id: 1,
            url: "https://a.com/x".into(),
            name: "x".into(),
            dir: "/tmp".into(),
            state: State::Running,
            size: None,
            done: 0,
            rate: 0.0,
            connections: 1,
            pieces: Vec::new(),
            heads: Vec::new(),
            error: None,
            note: None,
            added: 0,
            finished: None,
        };
        assert_eq!(
            (caption(&x), percent(&x)),
            ("asking a.com".into(), String::new())
        );
        x.done = 5_000_000;
        assert_eq!(caption(&x), "5.00 MB so far");
        x.size = Some(20_000_000);
        x.rate = 100_000.0;
        assert_eq!(caption(&x), "5.00 MB of 20.0 MB");
        assert_eq!(percent(&x), "25%");
        assert_eq!(speed(&x), "100 KB/s · 1× · 3 min left");
        x.state = State::Paused;
        assert_eq!(speed(&x), "");
        // Never 100% before it is.
        x.done = 19_999_999;
        assert_eq!(percent(&x), "99%");
    }
}
