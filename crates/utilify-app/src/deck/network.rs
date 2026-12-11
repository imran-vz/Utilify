//! The network instrument: the two rates over a graph of recent traffic,
//! and zoomed, the link, the session's totals and the speed test.

use super::draw;
use super::kit::{self, Tone};
use super::logic::rate_parts;
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, full_header, hash_debug, rail_name};
use crate::engine::SpeedTest;
use rune::{El, Tx, col, el, row, spacer, text};
use std::hash::{Hash, Hasher};
use utilify_core::format;
use utilify_core::speedtest;

/// Texels per sample in the graph.
const COL: i32 = 2;
/// The share of the graph's height download gets.
const SPLIT: f32 = 0.7;

pub(super) fn version(d: &Deck, h: &mut impl Hasher) {
    let s = &d.snap;
    hash_debug(h, &s.rates);
    hash_debug(h, &s.history);
    s.totals.hash(h);
    hash_debug(h, &s.speed_test);
    // The parts of the speed test's display that move with time.
    match &s.speed_test {
        SpeedTest::Running { started } => d.secs_since(*started).hash(h),
        SpeedTest::Done { finished, .. } => ago(d.secs_since(*finished)).hash(h),
        _ => {}
    }
}

pub(super) fn build(d: &Deck, k: &Ink, size: Size, w: f32, h: f32) -> El {
    match size {
        Size::Tile => tile(d, k, w, h),
        Size::Mini => mini(d, k, w),
        Size::Full => full(d, k, w),
    }
}

/// `LIVE`, or `OFFLINE` in the accent.
fn link_chip(d: &Deck, k: &Ink) -> El {
    match d.snap.rates.link {
        Some(_) => kit::chip(k, "live", false),
        // Before the first reading there's no link to be without.
        None if d.snap.history.is_empty() => kit::chip(k, "reading", false),
        None => kit::chip(k, "offline", true),
    }
}

/// One rate: its arrow, the number in the pixel face, the unit after it.
fn readout(d: &Deck, k: &Ink, id: &str, arrow: &str, rate: f64, cell: f32) -> El {
    let (number, unit) = rate_parts(rate);
    row()
        .items_end()
        .gap(2.0 * cell)
        .child(
            d.plates
                .text(&format!("{id}/arrow"), cell, arrow, k.faint),
        )
        .child(d.plates.text(id, cell, &number, k.ink))
        .child(text(unit).font(ty::NUM).color(k.dim))
}

/// The graph and its caption: each side's peak, and how far back it goes.
fn graph(d: &Deck, k: &Ink, id: &str, w: f32, h: f32) -> El {
    let s = &d.snap;
    let (tw, th) = ((w / 2.0).floor() as i32, (h / 2.0).floor() as i32);
    let shown = draw::window(&s.history, tw, COL);
    let (down_peak, up_peak) = draw::peaks(shown);
    let mut key = std::collections::hash_map::DefaultHasher::new();
    hash_debug(&mut key, &shown);
    let plate = d
        .plates
        .plate(id, 2.0, tw, th, key.finish(), k.ink, |c| {
            draw::rate_graph(c, tw, th, shown, COL, SPLIT)
        });
    let span = shown.len() as u64 * s.settings.interval_ms / 1000;
    let caption = if shown.is_empty() {
        "waiting for the first reading".to_string()
    } else {
        format!("last {}", format::span(span.max(1)))
    };
    let (down_peak, up_peak) = if shown.is_empty() {
        (String::new(), String::new())
    } else {
        (
            format!("peak ↓ {}", format::rate(down_peak)),
            format!("↑ {}", format::rate(up_peak)),
        )
    };
    col()
        .gap(5.0)
        .child(plate)
        .child(
            row()
                .w(w)
                .gap(12.0)
                .child(text(down_peak).font(ty::NUM_SMALL).color(k.faint))
                .child(text(up_peak).font(ty::NUM_SMALL).color(k.faint))
                .child(spacer())
                .child(text(caption).font(ty::NUM_SMALL).color(k.faint)),
        )
}

fn tile(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let inner = w - 24.0;
    let link = s.rates.link.as_ref().map_or("", |l| l.name.as_str());
    col()
        .size(w, h)
        .padding(12.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .h(11.0)
                .center_y()
                .gap(8.0)
                .child(kit::tag(d, k, Inst::Network.digit(), "NETWORK", 1.0, false))
                .child(spacer())
                .child(text(link).font(ty::SMALL).color(k.dim))
                .child(link_chip(d, k)),
        )
        .child(
            row()
                .w_full()
                .child(
                    el().w(inner / 2.0)
                        .child(readout(d, k, "net/tile/down", "↓", s.rates.down, 3.0)),
                )
                .child(readout(d, k, "net/tile/up", "↑", s.rates.up, 3.0)),
        )
        .child(graph(d, k, "net/tile/graph", inner, h - 24.0 - 11.0 - 21.0 - 24.0 - 17.0))
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let inner = w - 16.0;
    let tw = (inner / 2.0) as i32;
    let shown = draw::window(&s.history, tw, 1);
    let mut key = std::collections::hash_map::DefaultHasher::new();
    hash_debug(&mut key, &shown);
    col()
        .padding(8.0)
        .gap(7.0)
        .child(kit::tag(d, k, Inst::Network.digit(), rail_name(Inst::Network), 1.0, false))
        .child(
            d.plates
                .plate("net/mini/graph", 2.0, tw, 12, key.finish(), k.ink, |c| {
                    draw::rate_spark(c, tw, 12, shown)
                }),
        )
        .child(
            d.plates.text(
                "net/mini/down",
                2.0,
                &format!("↓{}", utilify_core::strip::rate_text(s.rates.down)),
                if s.rates.link.is_some() || s.history.is_empty() {
                    k.ink
                } else {
                    k.accent
                },
            ),
        )
}

/// `2 min`, in whole minutes once past the first, so it doesn't count
/// seconds.
fn ago(secs: u64) -> String {
    if secs < 60 {
        "just now".into()
    } else {
        format!("{} ago", format::span(secs))
    }
}

/// Whether `networkQuality` is installed. It ships with macOS, so it's
/// looked up once.
fn speed_test_available() -> bool {
    static AVAILABLE: std::sync::LazyLock<bool> = std::sync::LazyLock::new(speedtest::is_available);
    *AVAILABLE
}

/// What went wrong, in words, from `networkQuality`'s error.
fn speed_test_problem(error: &str, offline: bool) -> (&'static str, String) {
    if offline {
        return (
            "You're offline",
            "The test needs an internet connection. Connect, then try again.".into(),
        );
    }
    if error.contains("macOS 12") {
        return (
            "Speed test needs macOS 12 or later",
            "It uses macOS's own networkQuality tool, which this Mac doesn't have.".into(),
        );
    }
    if error.contains("did not complete") {
        return (
            "The test stopped early",
            "One of the two measurements didn't finish, often because the connection \
             dropped for a moment. Try again."
                .into(),
        );
    }
    (
        "The speed test didn't finish",
        format!("{error}. Try again in a moment."),
    )
}

/// One bar of the speed test's result: what, how much of the scale, and
/// the figure in Mbps.
fn result_bar(d: &Deck, k: &Ink, id: &str, label: &str, share: f64, bps: u64) -> El {
    let on = (share.clamp(0.0, 1.0) * 96.0).round() as i32;
    row()
        .w_full()
        .center_y()
        .gap(10.0)
        .child(el().w(62.0).child(text(label).font(ty::SMALL).color(k.dim)))
        .child(d.plates.plate(id, 2.0, 96, 4, on, k.ink, |c| {
            draw::level_bar(c, 0, 0, 96, 4, on as f32 / 96.0)
        }))
        .child(spacer())
        .child(kit::num(k, crate::mbps(bps)))
}

fn speed_test(d: &Deck, k: &Ink) -> El {
    let s = &d.snap;
    let offline = s.rates.link.is_none();
    let status = match &s.speed_test {
        SpeedTest::Idle => "not run yet".to_string(),
        SpeedTest::Running { started } => format!("testing, {} s", d.secs_since(*started)),
        SpeedTest::Done { finished, .. } => format!("Mbps · {}", ago(d.secs_since(*finished))),
        SpeedTest::Failed(_) => "didn't finish".to_string(),
    };
    let alarm = matches!(s.speed_test, SpeedTest::Failed(_));
    let mut body = col().w_full().gap(8.0).child(kit::head_row(
        k,
        "Speed test",
        text(status)
            .font(ty::NUM_SMALL)
            .color(if alarm { k.accent } else { k.faint }),
    ));
    match &s.speed_test {
        SpeedTest::Done { result, .. } => {
            let cap = s.rates.link.as_ref().map_or(0, |l| l.capacity_bps);
            let scale = cap.max(result.down_bps).max(result.up_bps).max(1) as f64;
            if cap > 0 {
                body = body.child(result_bar(
                    d,
                    k,
                    "net/test/link",
                    "Link rate",
                    cap as f64 / scale,
                    cap,
                ));
            }
            body = body
                .child(result_bar(
                    d,
                    k,
                    "net/test/down",
                    "Download",
                    result.down_bps as f64 / scale,
                    result.down_bps,
                ))
                .child(result_bar(
                    d,
                    k,
                    "net/test/up",
                    "Upload",
                    result.up_bps as f64 / scale,
                    result.up_bps,
                ));
            let mut latency = Vec::new();
            if let Some(ms) = result.idle_latency_ms {
                latency.push(format!("{ms:.0} ms idle"));
            }
            if let Some(loaded) = crate::loaded_latency_ms(result) {
                latency.push(format!("{loaded:.0} ms loaded"));
                latency.push(crate::latency_grade(loaded).to_string());
            }
            if !latency.is_empty() {
                body = body.child(kit::pair(k, "Latency", kit::num(k, latency.join(" · "))));
            }
        }
        SpeedTest::Failed(e) => {
            let (title, detail) = speed_test_problem(e, offline);
            body = body.child(kit::banner(
                k,
                Tone::Alarm,
                title,
                vec![kit::note(k, detail)],
                vec![],
            ));
        }
        SpeedTest::Running { started } => {
            let progress = d.secs_since(*started) as f32 / speedtest::MAX_RUNTIME.as_secs_f32();
            let on = (progress.clamp(0.0, 1.0) * 150.0).round() as i32;
            body = body
                .child(d.plates.plate("net/test/progress", 2.0, 150, 4, on, k.accent, |c| {
                    draw::level_bar(c, 0, 0, 150, 4, on as f32 / 150.0)
                }))
                .child(kit::note(k, "Measuring against Apple's servers."));
        }
        SpeedTest::Idle if !speed_test_available() => {
            body = body.child(kit::banner(
                k,
                Tone::Note,
                "Speed test needs macOS 12 or later",
                vec![kit::note(
                    k,
                    "It uses macOS's own networkQuality tool, which this Mac doesn't have.",
                )],
                vec![],
            ));
        }
        SpeedTest::Idle if offline => {
            body = body.child(kit::banner(
                k,
                Tone::Note,
                "You're offline",
                vec![kit::note(k, "Connect to a network to run a test.")],
                vec![],
            ));
        }
        SpeedTest::Idle => {
            body = body.child(kit::note(
                k,
                "Measures download, upload and latency against Apple's servers. \
                 Takes about 20 seconds.",
            ));
        }
    }
    let can_run = !offline && speed_test_available();
    let start = can_run.then(|| kit::act(|d, _| d.run(|m| m.start_speed_test())));
    let mut buttons = row().gap(6.0);
    buttons = match &s.speed_test {
        SpeedTest::Running { .. } => buttons.child(kit::button_accent(
            k,
            "speed-test-stop",
            "Stop",
            kit::act(|d, _| d.run(|m| m.cancel_speed_test())),
        )),
        SpeedTest::Failed(_) => buttons.child(kit::button(k, "speed-test", "Try again", true, start)),
        SpeedTest::Done { result, .. } => {
            let summary = crate::speed_test_summary(result);
            buttons
                .child(kit::button(k, "speed-test", "Run again", true, start))
                .child(kit::button(
                    k,
                    "speed-test-copy",
                    "Copy results",
                    false,
                    Some(kit::act(move |d, tx: &mut Tx| {
                        tx.copy(summary.clone());
                        d.toast(tx, "Results copied", None);
                    })),
                ))
        }
        SpeedTest::Idle => buttons.child(kit::button(k, "speed-test", "Run test", true, start)),
    };
    body.child(buttons)
}

fn full(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let inner = w - 32.0;
    let about = match &s.rates.link {
        Some(l) => {
            let mut parts = vec![l.name.clone()];
            if l.capacity_bps > 0 {
                parts.push(format::bits_per_sec(l.capacity_bps));
            }
            if let Some(u) = s.rates.utilization() {
                parts.push(format!("{} in use", format::percent(u)));
            }
            text(parts.join(" · ")).font(ty::SMALL).color(k.dim).truncate()
        }
        None => text("Not connected").font(ty::SMALL).color(k.accent),
    };
    let (down, up) = s.totals;
    let all = s.settings.notify_enabled;
    let left_w = 300.0;
    col()
        .w(w)
        .padding(16.0)
        .gap(12.0)
        .child(full_header(d, k, Inst::Network.digit(), "NETWORK", about))
        .child(graph(d, k, "net/full/graph", inner, 176.0))
        .child(
            row()
                .w_full()
                .items_end()
                .gap(22.0)
                .child(readout(d, k, "net/full/down", "↓", s.rates.down, 3.0))
                .child(readout(d, k, "net/full/up", "↑", s.rates.up, 3.0))
                .child(spacer())
                .child(
                    col()
                        .items_end()
                        .gap(2.0)
                        .child(text("SINCE LAUNCH").font(ty::HEAD).color(k.faint))
                        .child(kit::num(
                            k,
                            format!("↓ {}  ↑ {}", format::bytes(down), format::bytes(up)),
                        )),
                ),
        )
        .child(kit::rule(k))
        .child(
            row()
                .w_full()
                .gap(16.0)
                .child(el().w(left_w).child(speed_test(d, k)))
                .child(el().w(1.0).self_stretch().fill(k.rule))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(kit::head(k, "Menu bar and alerts"))
                        .child(el().h(4.0))
                        .child(kit::switch_row(
                            d,
                            k,
                            "show-rates",
                            "Show speeds",
                            Some("Both rates in the menu bar".into()),
                            s.settings.show_rates,
                            true,
                            |s| s.show_rates = !s.show_rates,
                        ))
                        .child(kit::switch_row(
                            d,
                            k,
                            "notify-offline",
                            "Notify when offline",
                            Some("After a minute without a connection".into()),
                            s.settings.notify_offline,
                            all,
                            |s| s.notify_offline = !s.notify_offline,
                        ))
                        .child(kit::switch_row(
                            d,
                            k,
                            "notify-speed-test",
                            "Notify when a test ends",
                            Some("Only while the deck is closed".into()),
                            s.settings.notify_speed_test,
                            all,
                            |s| s.notify_speed_test = !s.notify_speed_test,
                        )),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_test_problems_read_plainly() {
        assert_eq!(speed_test_problem("anything", true).0, "You're offline");
        assert_eq!(
            speed_test_problem("needs macOS 12", false).0,
            "Speed test needs macOS 12 or later"
        );
        assert_eq!(
            speed_test_problem("did not complete", false).0,
            "The test stopped early"
        );
        assert!(speed_test_problem("boom", false).1.starts_with("boom."));
    }

    #[test]
    fn ages_skip_the_seconds() {
        assert_eq!(ago(12), "just now");
        assert_eq!(ago(125), "2 min ago");
    }
}
