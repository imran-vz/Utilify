//! The storage instrument: the startup volume as a matrix of blocks, with
//! the warning zones marked on it, and zoomed, how used space has moved
//! and where those zones start.

use super::draw::{self, Layer, Matrix};
use super::kit::{self, Act};
use super::logic;
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, full_header, hash_debug, rail_name};
use rune::{El, PointerEvent, Tx, col, el, row, spacer, text};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use utilify_core::disk::DiskUsage;
use utilify_core::disk_history::{self, DiskSample};
use utilify_core::format;
use utilify_core::settings::StorageLevel;

/// The matrix on the grid and zoomed, in texels of 2 points.
const TILE: Matrix = Matrix {
    cols: 35,
    rows: 5,
    size: 5,
    gap: 1,
};
const FULL: Matrix = Matrix {
    cols: 44,
    rows: 5,
    size: 5,
    gap: 1,
};
/// The history chart, in texels.
const CHART: (i32, i32) = (266, 74);
/// A trend needs at least this much history behind it.
const TREND_MIN_SECS: u64 = 3_600;

pub(super) fn version(d: &Deck, h: &mut impl Hasher) {
    // Digested when they change (2,880 samples aren't worth formatting
    // on every snapshot).
    d.digest.disk.hash(h);
}

pub(super) fn build(d: &Deck, k: &Ink, size: Size, w: f32, h: f32) -> El {
    match size {
        Size::Tile => tile(d, k, w, h),
        Size::Mini => mini(d, k, w),
        Size::Full => full(d, k, w, h),
    }
}

/// The colour of used space: green while it's fine, amber past the warning
/// line, the accent past the critical one. The chip beside it says the
/// same in words, and the zones keep their own dots and outlines.
fn level_tint(d: &Deck, k: &Ink, disk: DiskUsage) -> rune::Color {
    match d.snap.settings.storage_level(disk.used_fraction()) {
        StorageLevel::Ok => k.good,
        StorageLevel::Warn => k.warn,
        StorageLevel::Danger => k.accent,
    }
}

/// The volume as blocks, in the level's colour with the part past the
/// critical mark in the accent.
fn matrix(d: &Deck, k: &Ink, id: &str, m: Matrix, disk: DiskUsage) -> El {
    let (warn, critical) = d.snap.settings.storage_thresholds();
    let used = disk.used_fraction();
    // What the picture can show: sixteenths of a block, whole percents.
    let key = (
        (used * m.blocks() as f64 * 16.0).round() as i64,
        (warn * 100.0).round() as i64,
        (critical * 100.0).round() as i64,
        m,
    );
    let layer = |layer: Layer, tint| {
        d.plates.plate(
            &format!("{id}/{layer:?}"),
            2.0,
            m.width(),
            m.height(),
            key,
            tint,
            |c| draw::block_matrix(c, m, used, warn, critical, layer),
        )
    };
    el().size(m.width() as f32 * 2.0, m.height() as f32 * 2.0)
        .child(layer(Layer::Ink, level_tint(d, k, disk)).absolute(0.0, 0.0))
        .child(layer(Layer::Accent, k.accent).absolute(0.0, 0.0))
}

fn level_chip(d: &Deck, k: &Ink, disk: DiskUsage) -> El {
    match d.snap.settings.storage_level(disk.used_fraction()) {
        StorageLevel::Ok => kit::chip(k, "ok", false),
        StorageLevel::Warn => kit::chip(k, "filling up", false),
        StorageLevel::Danger => kit::chip(k, "nearly full", true),
    }
}

/// The stored samples with the live reading on the end.
fn samples(d: &Deck) -> Vec<DiskSample> {
    let s = &d.snap;
    let now = s
        .disk_history
        .samples()
        .last()
        .map_or(0, |l| l.at)
        .max(disk_history::unix_now());
    s.disk_history.with_live(now, s.disk)
}

/// How used space moved over the history: `+4.20 GB in 12 d`, and the
/// rate a day once there is a day of it.
fn trend(samples: &[DiskSample]) -> Option<(String, Option<String>)> {
    let (first, last) = (samples.first()?, samples.last()?);
    let secs = last.at.saturating_sub(first.at);
    if secs < TREND_MIN_SECS {
        return None;
    }
    let delta = last.used as i64 - first.used as i64;
    let moved = format!("{} in {}", format::bytes_delta(delta), format::span(secs));
    let days = secs as f64 / 86_400.0;
    let rate = (days >= 1.0).then(|| {
        format!(
            "{} a day",
            format::bytes_delta((delta as f64 / days).round() as i64)
        )
    });
    Some((moved, rate))
}

fn waiting(d: &Deck, k: &Ink, id: &str, w: f32, h: f32) -> El {
    kit::empty(
        d,
        k,
        id,
        w,
        h,
        "Reading the disk",
        "The first reading takes a moment.",
    )
}

fn tile(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let mut body = col().size(w, h).padding(12.0).gap(10.0);
    let mut head = row()
        .w_full()
        .h(11.0)
        .center_y()
        .gap(8.0)
        .child(kit::tag(d, k, Inst::Storage.digit(), "STORAGE", 1.0, false))
        .child(spacer());
    let Some(disk) = s.disk else {
        return body
            .child(head)
            .child(waiting(d, k, "storage/tile", w - 24.0, h - 24.0 - 21.0));
    };
    let history = samples(d);
    if let Some((moved, _)) = trend(&history) {
        head = head.child(text(moved).font(ty::NUM_SMALL).color(k.faint));
    }
    head = head.child(level_chip(d, k, disk));
    let alarm = s.settings.storage_level(disk.used_fraction()) == StorageLevel::Danger;
    body = body
        .child(head)
        .child(
            row()
                .w_full()
                .items_end()
                .gap(10.0)
                .child(d.plates.text(
                    "storage/tile/pct",
                    4.0,
                    &format::percent(disk.used_fraction()),
                    if alarm { k.accent } else { k.ink },
                ))
                .child(text("used").font(ty::SMALL).color(k.dim))
                .child(spacer())
                .child(
                    col()
                        .items_end()
                        .gap(1.0)
                        .child(kit::num(
                            k,
                            format!("{} free", format::bytes(disk.available)),
                        ))
                        .child(
                            text(format!(
                                "{} of {}",
                                format::bytes(disk.used()),
                                format::bytes(disk.total)
                            ))
                            .font(ty::NUM_SMALL)
                            .color(k.faint),
                        ),
                ),
        )
        .child(matrix(d, k, "storage/tile/matrix", TILE, disk));
    body
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let tw = ((w - 16.0) / 2.0) as i32;
    let body = col().padding(8.0).gap(7.0).child(kit::tag(
        d,
        k,
        Inst::Storage.digit(),
        rail_name(Inst::Storage),
        1.0,
        false,
    ));
    let Some(disk) = s.disk else {
        return body.child(text("reading").font(ty::NUM_SMALL).color(k.dim));
    };
    let used = disk.used_fraction();
    let tint = level_tint(d, k, disk);
    let on = (used * tw as f64).round() as i32;
    body.child(
        d.plates
            .text("storage/mini/pct", 2.0, &format::percent(used), tint),
    )
    .child(
        d.plates
            .plate("storage/mini/bar", 2.0, tw, 3, on, tint, |c| {
                draw::level_bar(c, 0, 0, tw, 3, on as f32 / tw as f32)
            }),
    )
    .child(
        text(format!("{} free", format::bytes(disk.available)))
            .font(ty::NUM_SMALL)
            .color(k.dim),
    )
}

/// Used space over the stored history. Moving over it reads off a sample.
fn history(d: &Deck, k: &Ink, list: &[DiskSample]) -> El {
    let (tw, th) = CHART;
    let tint = d.snap.disk.map_or(k.ink, |disk| level_tint(d, k, disk));
    let (w, h) = (tw as f32 * 2.0, th as f32 * 2.0);
    let spanned = list
        .first()
        .zip(list.last())
        .map_or(0, |(a, b)| b.at.saturating_sub(a.at));
    let hover = d.ui.storage_hover.filter(|i| *i < list.len());
    let reading = match (hover.map(|i| list[i]), list.last(), trend(list)) {
        (Some(at), Some(last), _) => {
            let ago = last.at.saturating_sub(at.at);
            let when = if ago < 60 {
                "now".to_string()
            } else {
                format!("{} ago", format::span(ago))
            };
            format!("{when} · {} used", format::bytes(at.used))
        }
        (None, _, Some((moved, rate))) => match rate {
            Some(rate) => format!("{moved} · {rate}"),
            None => moved,
        },
        _ => String::new(),
    };
    let mut out = col().w(w).gap(6.0).child(kit::head_row(
        k,
        "Used space over time",
        text(reading)
            .font(ty::NUM_SMALL)
            .color(if hover.is_some() { k.ink } else { k.faint }),
    ));
    if list.len() < 2 || spanned < TREND_MIN_SECS {
        return out.child(kit::empty(
            d,
            k,
            "storage/history",
            w,
            h,
            "Collecting history",
            "Utilify notes used space every 15 minutes. A chart shows after the first hour.",
        ));
    }
    let points = disk_history::graph_points(list, (tw - 1) as f32, (th - 1) as f32);
    let mut key = std::collections::hash_map::DefaultHasher::new();
    hash_debug(&mut key, &points);
    hash_debug(&mut key, &hover);
    let xs: Rc<Vec<f32>> = Rc::new(points.iter().map(|p| p.0).collect());
    let chart = d
        .plates
        .plate("storage/history", 2.0, tw, th, key.finish(), tint, |c| {
            draw::history_chart(c, tw, th, &points, hover)
        })
        .key("storage-chart")
        .on_pointer_move_local(move |d: &mut Deck, p: PointerEvent, _: &mut Tx| {
            let x = p.x / 2.0;
            let near = xs
                .iter()
                .enumerate()
                .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()))
                .map(|(i, _)| i);
            if d.ui.storage_hover != near {
                d.ui.storage_hover = near;
            }
        })
        .on_hover_change(|d: &mut Deck, inside: bool, _: &mut Tx| {
            if !inside {
                d.ui.storage_hover = None;
            }
        });
    out = out.child(chart).child(
        row()
            .w_full()
            .child(
                text(format!("{} ago", format::span(spanned)))
                    .font(ty::NUM_SMALL)
                    .color(k.faint),
            )
            .child(spacer())
            .child(text("now").font(ty::NUM_SMALL).color(k.faint)),
    );
    out
}

/// Move one threshold a step, keeping warning below critical.
fn threshold(to: Option<(u8, u8)>) -> Option<Act> {
    to.map(|(warn, critical)| {
        kit::act(move |d, _| {
            d.run(move |m| {
                m.update_settings(move |s| {
                    s.storage_warn_pct = warn;
                    s.storage_danger_pct = critical;
                })
            })
        })
    })
}

fn full(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let inner = w - 32.0;
    let page = col().size(w, h).padding(16.0).gap(12.0);
    let Some(disk) = s.disk else {
        return page
            .child(full_header(
                d,
                k,
                Inst::Storage.digit(),
                "STORAGE",
                text("Startup volume").font(ty::SMALL).color(k.dim),
            ))
            .child(waiting(d, k, "storage/full", inner, 200.0));
    };
    let set = &s.settings;
    let (warn, critical) = (set.storage_warn_pct, set.storage_danger_pct);
    let about = row()
        .gap(8.0)
        .center_y()
        .child(
            el().grow(1.0).min_w(0.0).child(
                text(format!(
                    "Startup volume · {} used of {} · {} free",
                    format::bytes(disk.used()),
                    format::bytes(disk.total),
                    format::bytes(disk.available)
                ))
                .font(ty::SMALL)
                .color(k.dim)
                .truncate(),
            ),
        )
        .child(level_chip(d, k, disk));
    let alarm = set.storage_level(disk.used_fraction()) == StorageLevel::Danger;
    let list = samples(d);
    let step =
        |critical_moves, up| threshold(logic::storage_step(warn, critical, critical_moves, up));
    page.child(full_header(d, k, Inst::Storage.digit(), "STORAGE", about))
        .child(
            row()
                .w_full()
                .items_end()
                .gap(10.0)
                .child(d.plates.text(
                    "storage/full/pct",
                    3.0,
                    &format::percent(disk.used_fraction()),
                    if alarm { k.accent } else { k.ink },
                ))
                .child(text("used").font(ty::SMALL).color(k.dim))
                .child(spacer())
                .child(
                    text(format!(
                        "one block is {} · dotted from {warn}% · outlined from {critical}%",
                        format::bytes(disk.total / FULL.blocks() as u64)
                    ))
                    .font(ty::NUM_SMALL)
                    .color(k.faint),
                ),
        )
        .child(matrix(d, k, "storage/full/matrix", FULL, disk))
        .child(history(d, k, &list))
        .child(kit::rule(k))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(
                    col()
                        .w((inner - 33.0) / 2.0)
                        .child(kit::setting(
                            k,
                            "Warning from",
                            Some("Shown as dotted blocks".into()),
                            kit::stepper(
                                k,
                                "storage-warn",
                                &format!("{warn}%"),
                                96.0,
                                false,
                                step(false, false),
                                step(false, true),
                            ),
                        ))
                        .child(kit::setting(
                            k,
                            "Critical from",
                            Some("Shown in the accent".into()),
                            kit::stepper(
                                k,
                                "storage-critical",
                                &format!("{critical}%"),
                                96.0,
                                false,
                                step(true, false),
                                step(true, true),
                            ),
                        )),
                )
                .child(el().w(1.0).self_stretch().fill(k.rule))
                .child(col().grow(1.0).min_w(0.0).child(kit::switch_row(
                    d,
                    k,
                    "storage-notify",
                    "Notify when critical",
                    Some(format!("Once, when used space passes {critical}%")),
                    set.storage_notify,
                    set.notify_enabled,
                    |s| s.storage_notify = !s.storage_notify,
                ))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(at: u64, used: u64) -> DiskSample {
        DiskSample {
            at,
            used,
            total: 1 << 40,
        }
    }

    #[test]
    fn trends_need_an_hour_and_rates_a_day() {
        assert_eq!(trend(&[sample(0, 10), sample(600, 20)]), None);
        let (moved, rate) = trend(&[sample(0, 0), sample(7_200, 2_000_000_000)]).unwrap();
        assert_eq!(moved, "+2.00 GB in 2 h");
        assert_eq!(rate, None);
        let (_, rate) = trend(&[sample(0, 4_000_000_000), sample(2 * 86_400, 0)]).unwrap();
        assert_eq!(rate.as_deref(), Some("−2.00 GB a day"));
    }

    #[test]
    fn the_matrices_fit_their_modules() {
        assert!(TILE.width() as f32 * 2.0 <= 420.0);
        assert!(FULL.width() as f32 * 2.0 <= 532.0);
    }
}
