//! The network instrument: the two rates over a graph of recent traffic,
//! and zoomed, the link, the session's totals and the speed test.

use super::draw::{self, Half};
use super::kit::{self, Tone};
use super::logic::rate_parts;
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, full_header, rail_name};
use crate::engine::SpeedTest;
use rune::{Color, El, Tx, col, el, row, spacer, text};
use std::hash::{Hash, Hasher};
use utilify_core::format;
use utilify_core::speedtest;

/// Texels per sample in the graph.
const COL: i32 = 2;
/// The share of the graph's height download gets.
const SPLIT: f32 = 0.7;
/// The zoomed graph's height in points.
const FULL_GRAPH_H: f32 = 176.0;
/// Room the tile keeps for everything but its graph: padding, the header,
/// the readouts, the caption and the gaps between.
const TILE_CHROME_H: f32 = 24.0 + 11.0 + 21.0 + 24.0 + 17.0;

/// What the elements depend on, leaving out what is drawn live: the graph,
/// the digits of the rates, the captions and totals. A rate's digits are
/// drawn into a picture of fixed width, so the width is part of the shape.
pub(super) fn version(d: &Deck, size: Size, h: &mut impl Hasher) {
    let s = &d.snap;
    s.rates
        .link
        .as_ref()
        .map(|l| (&l.name, l.capacity_bps))
        .hash(h);
    s.history.is_empty().hash(h);
    match size {
        Size::Mini => draw::text_width(&mini_rate(d)).hash(h),
        Size::Tile | Size::Full => {
            for rate in [s.rates.down, s.rates.up] {
                let (number, unit) = rate_parts(rate);
                (draw::text_width(&number), unit).hash(h);
            }
        }
    }
    if size == Size::Full {
        d.digest.speed_test.hash(h);
        // The parts of the speed test's display that move with time.
        match &s.speed_test {
            SpeedTest::Running { started } => d.secs_since(*started).hash(h),
            SpeedTest::Done { finished, .. } => ago(d.secs_since(*finished)).hash(h),
            _ => {}
        }
    }
}

/// Draw what moves with every tick at `size`, `w` by `h` points.
pub(super) fn live(d: &Deck, size: Size, w: f32, h: f32) {
    let s = &d.snap;
    match size {
        Size::Tile => {
            graph_live(d, "net/tile/graph", w - 24.0, h - TILE_CHROME_H);
            d.plates
                .paint_text("net/tile/down", &rate_parts(s.rates.down).0);
            d.plates
                .paint_text("net/tile/up", &rate_parts(s.rates.up).0);
        }
        Size::Mini => {
            spark_live(d, w);
            d.plates.paint_text("net/mini/down", &mini_rate(d));
        }
        Size::Full => {
            graph_live(d, "net/full/graph", w - 32.0, FULL_GRAPH_H);
            d.plates
                .paint_text("net/full/down", &rate_parts(s.rates.down).0);
            d.plates
                .paint_text("net/full/up", &rate_parts(s.rates.up).0);
            d.texts.set("net/full/about", &about(d));
            d.texts.set("net/full/totals", &totals(d));
        }
    }
}

pub(super) fn build(d: &Deck, k: &Ink, size: Size, w: f32, h: f32) -> El {
    // The pictures and words first, so the elements bind to what is current.
    live(d, size, w, h);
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

/// One rate: its arrow in the series' colour, the number in the pixel
/// face, the unit after it. The number is drawn live ([`live`]).
fn readout(d: &Deck, k: &Ink, id: &str, arrow: &str, tint: Color, rate: f64, cell: f32) -> El {
    let (number, unit) = rate_parts(rate);
    row()
        .items_end()
        .gap(2.0 * cell)
        .child(d.plates.text(&format!("{id}/arrow"), cell, arrow, tint))
        .child(
            d.plates
                .show(id, cell, draw::text_width(&number), draw::GLYPH_H, k.ink),
        )
        .child(text(unit).font(ty::NUM).color(k.dim))
}

/// The graph's size in texels for a box `w` by `h` points.
fn graph_texels(w: f32, h: f32) -> (i32, i32) {
    ((w / 2.0).floor() as i32, (h / 2.0).floor() as i32)
}

/// Draw the graph's two halves, and its captions: each side's peak, and
/// how far back it goes.
fn graph_live(d: &Deck, id: &str, w: f32, h: f32) {
    let s = &d.snap;
    let (tw, th) = graph_texels(w, h);
    let shown = draw::window(&s.history, tw, COL);
    let mut key = draw::Fx::default();
    draw::hash_points(&mut key, shown);
    let key = key.finish();
    for half in [Half::Down, Half::Up] {
        let (_, rows) = half.rows(th, SPLIT);
        d.plates
            .paint(&format!("{id}/{half:?}"), tw, rows, key, |c| {
                draw::rate_graph(c, tw, th, shown, COL, SPLIT, half)
            });
    }
    let (down_peak, up_peak) = draw::peaks(shown);
    let span = shown.len() as u64 * s.settings.interval_ms / 1000;
    let (caption, down_peak, up_peak) = if shown.is_empty() {
        (
            "waiting for the first reading".to_string(),
            String::new(),
            String::new(),
        )
    } else {
        (
            format!("last {}", format::span(span.max(1))),
            format!("peak ↓ {}", format::rate(down_peak)),
            format!("↑ {}", format::rate(up_peak)),
        )
    };
    d.texts.set(&format!("{id}/caption"), &caption);
    d.texts.set(&format!("{id}/down-peak"), &down_peak);
    d.texts.set(&format!("{id}/up-peak"), &up_peak);
}

/// The graph and its caption, bound to what [`graph_live`] draws.
fn graph(d: &Deck, k: &Ink, id: &str, w: f32, h: f32) -> El {
    let (tw, th) = graph_texels(w, h);
    let half = |half: Half, tint| {
        let (_, rows) = half.rows(th, SPLIT);
        d.plates
            .show(&format!("{id}/{half:?}"), 2.0, tw, rows, tint)
    };
    let caption = |part: &str, color| {
        let tid = format!("{id}/{part}");
        let value = d.texts.get(&tid);
        d.texts.bind(
            &tid,
            &value,
            text(value.to_string()).font(ty::NUM_SMALL).color(color),
        )
    };
    col()
        .gap(5.0)
        .child(
            col()
                .child(half(Half::Down, k.down))
                .child(half(Half::Up, k.up)),
        )
        .child(
            row()
                .w(w)
                .gap(12.0)
                .child(caption("down-peak", k.faint))
                .child(caption("up-peak", k.faint))
                .child(spacer())
                .child(caption("caption", k.faint)),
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
                .child(kit::tag(d, k, Inst::Network.cap(), "NETWORK", 1.0, false))
                .child(spacer())
                .child(text(link).font(ty::SMALL).color(k.dim))
                .child(link_chip(d, k)),
        )
        .child(
            row()
                .w_full()
                .child(el().w(inner / 2.0).child(readout(
                    d,
                    k,
                    "net/tile/down",
                    "↓",
                    k.down,
                    s.rates.down,
                    3.0,
                )))
                .child(readout(d, k, "net/tile/up", "↑", k.up, s.rates.up, 3.0)),
        )
        .child(graph(d, k, "net/tile/graph", inner, h - TILE_CHROME_H))
}

/// The rail's download rate: `↓1.2M`.
fn mini_rate(d: &Deck) -> String {
    format!("↓{}", utilify_core::strip::rate_text(d.snap.rates.down))
}

/// The rail's graph is this wide, in texels, in a slot `w` points wide.
fn spark_texels(w: f32) -> i32 {
    ((w - 16.0) / 2.0) as i32
}

fn spark_live(d: &Deck, w: f32) {
    let tw = spark_texels(w);
    let shown = draw::window(&d.snap.history, tw, 1);
    let mut key = draw::Fx::default();
    draw::hash_points(&mut key, shown);
    d.plates.paint("net/mini/graph", tw, 12, key.finish(), |c| {
        draw::rate_spark(c, tw, 12, shown)
    });
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let tw = spark_texels(w);
    let rate = mini_rate(d);
    col()
        .padding(8.0)
        .gap(6.0)
        .child(kit::tag(
            d,
            k,
            Inst::Network.cap(),
            rail_name(Inst::Network),
            1.0,
            false,
        ))
        .child(d.plates.show("net/mini/graph", 2.0, tw, 12, k.down))
        .child(d.plates.show(
            "net/mini/down",
            2.0,
            draw::text_width(&rate),
            draw::GLYPH_H,
            if s.rates.link.is_some() || s.history.is_empty() {
                k.ink
            } else {
                k.accent
            },
        ))
}

/// The zoomed header's line: the link, its rate and how much of it is in
/// use.
fn about(d: &Deck) -> String {
    let s = &d.snap;
    match &s.rates.link {
        Some(l) => {
            let mut parts = vec![l.name.clone()];
            if l.capacity_bps > 0 {
                parts.push(format::bits_per_sec(l.capacity_bps));
            }
            if let Some(u) = s.rates.utilization() {
                parts.push(format!("{} in use", format::percent(u)));
            }
            parts.join(" · ")
        }
        None => "Not connected".into(),
    }
}

/// Traffic since launch: `↓ 48.3 GB  ↑ 3.12 GB`.
fn totals(d: &Deck) -> String {
    let (down, up) = d.snap.totals;
    format!("↓ {}  ↑ {}", format::bytes(down), format::bytes(up))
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
                .child(
                    d.plates
                        .plate("net/test/progress", 2.0, 150, 4, on, k.accent, |c| {
                            draw::level_bar(c, 0, 0, 150, 4, on as f32 / 150.0)
                        }),
                )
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
        SpeedTest::Failed(_) => {
            buttons.child(kit::button(k, "speed-test", "Try again", true, start))
        }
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
    let words = about(d);
    let about = d.texts.bind_fixed(
        "net/full/about",
        &words,
        text(words.clone())
            .font(ty::SMALL)
            .color(if s.rates.link.is_some() {
                k.dim
            } else {
                k.accent
            })
            .truncate(),
    );
    let sums = totals(d);
    let all = s.settings.notify_enabled;
    let left_w = 300.0;
    col()
        .w(w)
        .padding(16.0)
        .gap(12.0)
        .child(full_header(d, k, Inst::Network.cap(), "NETWORK", about))
        .child(graph(d, k, "net/full/graph", inner, FULL_GRAPH_H))
        .child(
            row()
                .w_full()
                .items_end()
                .gap(22.0)
                .child(readout(
                    d,
                    k,
                    "net/full/down",
                    "↓",
                    k.down,
                    s.rates.down,
                    3.0,
                ))
                .child(readout(d, k, "net/full/up", "↑", k.up, s.rates.up, 3.0))
                .child(spacer())
                .child(
                    col()
                        .items_end()
                        .gap(2.0)
                        .child(text("SINCE LAUNCH").font(ty::HEAD).color(k.faint))
                        .child(
                            d.texts
                                .bind("net/full/totals", &sums, kit::num(k, sums.clone())),
                        ),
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
                            "Show speed",
                            Some("Download plus upload, in the menu bar".into()),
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

    /// A graph wider than the history it is given starts with a gap at
    /// the left that never fills.
    #[test]
    fn the_history_fills_every_graph() {
        use super::super::Panel;
        use utilify_core::monitor::HISTORY_LEN;
        for panel in [Panel::Overview, Panel::Network, Panel::Fans] {
            let ([_, _, w, h], size) = Inst::Network.place(panel);
            let slots = match size {
                Size::Tile => graph_texels(w - 24.0, h - TILE_CHROME_H).0 / COL,
                Size::Full => graph_texels(w - 32.0, FULL_GRAPH_H).0 / COL,
                Size::Mini => spark_texels(w),
            };
            assert!(slots as usize <= HISTORY_LEN, "{size:?}: {slots} slots");
        }
    }

    #[test]
    fn ages_skip_the_seconds() {
        assert_eq!(ago(12), "just now");
        assert_eq!(ago(125), "2 min ago");
    }
}
