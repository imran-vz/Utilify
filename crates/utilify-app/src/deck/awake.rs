//! The keep-awake instrument: one big switch and a few quick lengths, and
//! zoomed, every way to start a session and what a session lets the Mac do.

use super::draw;
use super::kit::{self, Act};
use super::logic::{self, FOR_DEFAULT};
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, full_header, hash_debug, rail_name};
use rune::{El, col, el, row, spacer, text};
use std::hash::{Hash, Hasher};
use std::time::Duration;
use utilify_core::awake::{self, Activation, Mode};
use utilify_core::format;

pub(super) fn version(d: &Deck, h: &mut impl Hasher) {
    let s = &d.snap;
    hash_debug(
        h,
        &s.awake.as_ref().map(|a| (a.mode, a.activation, &a.subject)),
    );
    s.awake_status.hash(h);
    started_ago(d).hash(h);
    (s.awake_total.as_secs() / 60).hash(h);
    (s.power.on_battery, s.power.has_battery).hash(h);
}

pub(super) fn build(d: &Deck, k: &Ink, size: Size, w: f32, h: f32) -> El {
    match size {
        Size::Tile => tile(d, k, w, h),
        Size::Mini => mini(d, k, w),
        Size::Full => full(d, k, w, h),
    }
}

fn start(mode: Mode, subject: Option<String>) -> Act {
    kit::act(move |d, _| {
        let subject = subject.clone();
        d.run(move |m| m.start_keep_awake(mode, Activation::Manual, subject));
    })
}

fn stop() -> Act {
    kit::act(|d, _| d.run(|m| m.stop_keep_awake()))
}

/// What the session is doing, or that there isn't one.
fn status(d: &Deck) -> String {
    d.snap
        .awake_status
        .clone()
        .unwrap_or_else(|| "The Mac sleeps as usual".into())
}

/// `12 min ago`, in whole minutes.
fn started_ago(d: &Deck) -> Option<String> {
    let secs = d.secs_since(d.snap.awake.as_ref()?.started);
    Some(if secs < 60 {
        "just now".into()
    } else {
        format!("{} ago", format::span(secs))
    })
}

/// The switch: on starts an open-ended session, off ends whatever runs.
fn switch(d: &Deck, k: &Ink, key: &str, tw: i32, th: i32) -> El {
    let on = d.snap.awake.is_some();
    let flip = if on {
        stop()
    } else {
        start(Mode::Indefinite, None)
    };
    d.plates
        .plate(
            &format!("awake/switch/{tw}x{th}"),
            2.0,
            tw,
            th,
            on,
            if on { k.awake } else { k.ink },
            |c| draw::switch(c, tw, th, on),
        )
        .key(key)
        .role("switch")
        .label("Keep awake")
        .checked(on)
        .on_press(move |d: &mut Deck, tx: &mut rune::Tx| flip(d, tx))
}

/// The lengths offered on the tile, and the mode each starts.
const QUICK: [(&str, Mode); 5] = [
    ("30m", Mode::For(Duration::from_secs(30 * 60))),
    ("1h", Mode::For(Duration::from_secs(60 * 60))),
    ("2h", Mode::For(Duration::from_secs(2 * 60 * 60))),
    ("∞", Mode::Indefinite),
    ("file", Mode::WhileFileDownloading),
];

fn tile(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let on = s.awake.is_some();
    let running = s.awake.as_ref().map(|a| a.mode);
    let chosen = QUICK
        .iter()
        .position(|(_, m)| Some(*m) == running)
        .unwrap_or(usize::MAX);
    let choices = QUICK
        .iter()
        .map(|(label, mode)| (label.to_string(), Some(start(*mode, None))))
        .collect();
    col()
        .size(w, h)
        .padding(12.0)
        .gap(10.0)
        .child(
            row()
                .w_full()
                .h(11.0)
                .center_y()
                .child(kit::tag(d, k, Inst::Awake.digit(), "AWAKE", 1.0, false))
                .child(spacer())
                .child(kit::chip(k, if on { "holding" } else { "idle" }, on)),
        )
        .child(switch(d, k, "awake-switch", ((w - 24.0) / 2.0) as i32, 26))
        .child(
            col()
                .w_full()
                .gap(1.0)
                .child(
                    text(status(d))
                        .font(ty::STRONG)
                        .color(if on { k.accent } else { k.ink })
                        .truncate(),
                )
                .child(
                    text(format::kept_awake(s.awake_total.as_secs()))
                        .font(ty::SMALL)
                        .color(k.faint)
                        .truncate(),
                ),
        )
        .child(spacer())
        .child(
            col()
                .w_full()
                .gap(5.0)
                .child(kit::head(k, "Keep awake for"))
                .child(kit::segmented(k, "awake-quick", choices, chosen).w_full()),
        )
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let on = s.awake.is_some();
    let tw = ((w - 16.0) / 2.0) as i32;
    col()
        .padding(8.0)
        .gap(7.0)
        .child(kit::tag(
            d,
            k,
            Inst::Awake.digit(),
            rail_name(Inst::Awake),
            1.0,
            false,
        ))
        .child(d.plates.plate(
            "awake/mini/switch",
            2.0,
            tw,
            15,
            on,
            if on { k.awake } else { k.dim },
            |c| draw::switch(c, tw, 15, on),
        ))
        .child(
            el().w(w - 16.0).child(
                text(match &s.awake_status {
                    Some(status) => status.clone(),
                    None => "off".into(),
                })
                .font(ty::NUM_SMALL)
                .color(if on { k.accent } else { k.dim })
                .truncate(),
            ),
        )
}

/// A custom length, short enough for a stepper: `45 min`, `2 h`,
/// `1 h 30 m`.
fn length(mins: u32) -> String {
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} m"),
    }
}

/// One way to start a session: what it is, any value it takes, and Start,
/// or Stop while it is the one running.
fn way(
    k: &Ink,
    key: &str,
    title: &str,
    detail: &str,
    value: Option<El>,
    running: bool,
    go: Option<Act>,
) -> El {
    let button = if running {
        kit::button_accent(k, &format!("{key}-stop"), "Stop", stop())
    } else {
        kit::button(k, &format!("{key}-start"), "Start", false, go)
    };
    let mut controls = row().gap(6.0).center_y();
    if let Some(v) = value {
        controls = controls.child(v);
    }
    kit::setting(
        k,
        title,
        (!detail.is_empty()).then(|| detail.to_string()),
        controls.child(el().w(52.0).justify_end().child(button)),
    )
}

fn ways(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let running = s.awake.as_ref().map(|a| a.mode);
    let mins = d.ui.for_mins.unwrap_or(FOR_DEFAULT);
    let until =
        d.ui.until
            .unwrap_or_else(|| logic::default_until(awake::local_secs_of_day()));
    let for_step =
        |up| logic::for_step(mins, up).map(|v| kit::act(move |d, _| d.ui.for_mins = Some(v)));
    let until_step = |up| {
        let v = logic::until_step(until, up);
        Some(kit::act(move |d, _| d.ui.until = Some(v)))
    };
    let app = d.ui.apps.get(d.ui.app);
    let n = d.ui.apps.len();
    let app_step = |up| {
        (n > 1).then(|| kit::act(move |d, _| d.ui.app = logic::wrap(d.ui.app, d.ui.apps.len(), up)))
    };
    let following = s
        .awake
        .as_ref()
        .filter(|a| matches!(a.mode, Mode::WhileApp(_)))
        .and_then(|a| a.subject.clone());
    col()
        .w(w)
        .child(kit::head(k, "Start a session"))
        .child(el().h(4.0))
        .child(way(
            k,
            "awake-indefinite",
            "Until stopped",
            "",
            None,
            running == Some(Mode::Indefinite),
            Some(start(Mode::Indefinite, None)),
        ))
        .child(way(
            k,
            "awake-for",
            "For",
            "",
            Some(kit::stepper(
                k,
                "awake-for-mins",
                &length(mins),
                112.0,
                false,
                for_step(false),
                for_step(true),
            )),
            matches!(running, Some(Mode::For(_))),
            Some(start(
                Mode::For(Duration::from_secs(mins as u64 * 60)),
                None,
            )),
        ))
        .child(way(
            k,
            "awake-until",
            "Until",
            "",
            Some(kit::stepper(
                k,
                "awake-until-time",
                &awake::clock(until),
                112.0,
                false,
                until_step(false),
                until_step(true),
            )),
            matches!(running, Some(Mode::Until(_))),
            Some(start(Mode::Until(until), None)),
        ))
        .child(way(
            k,
            "awake-app",
            "While this runs",
            "",
            Some(kit::stepper(
                k,
                "awake-app-pick",
                &match (&following, app) {
                    (Some(name), _) => name.clone(),
                    (None, Some(a)) => a.name.clone(),
                    (None, None) => "no apps open".into(),
                },
                112.0,
                true,
                app_step(false),
                app_step(true),
            )),
            following.is_some(),
            app.map(|a| start(Mode::WhileApp(a.pid), Some(a.name.clone()))),
        ))
        .child(way(
            k,
            "awake-file",
            "While a file downloads",
            "Watches the Downloads folder",
            None,
            running == Some(Mode::WhileFileDownloading),
            Some(start(Mode::WhileFileDownloading, None)),
        ))
        .child(way(
            k,
            "awake-network",
            "While the network is busy",
            &format!(
                "Ends after {} below {}",
                format::span(awake::NETWORK_GRACE.as_secs()),
                format::rate(awake::NETWORK_BUSY)
            ),
            None,
            running == Some(Mode::WhileNetworkBusy),
            Some(start(Mode::WhileNetworkBusy, None)),
        ))
}

fn options(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let set = &s.settings;
    let all = set.notify_enabled;
    let lid_note = if !set.awake_allow_closed_display_sleep && s.power.on_battery {
        "On battery now: a shut lid won't sleep the Mac"
    } else {
        "Off keeps it awake with the lid shut"
    };
    let saver = set.awake_screen_saver && !set.awake_allow_display_sleep;
    let mins = set.awake_screen_saver_mins;
    let low = set.low_battery_pct;
    let low_on = all && set.notify_low_battery_awake;
    col()
        .w(w)
        .child(kit::head(k, "While a session runs"))
        .child(el().h(4.0))
        .child(kit::switch_row(
            d,
            k,
            "awake-display-sleep",
            "Let the display sleep",
            Some("The Mac stays awake, the screen may go dark".into()),
            set.awake_allow_display_sleep,
            true,
            |s| s.awake_allow_display_sleep = !s.awake_allow_display_sleep,
        ))
        .child(kit::switch_row(
            d,
            k,
            "awake-lid-sleep",
            "Sleep when the lid closes",
            Some(lid_note.into()),
            set.awake_allow_closed_display_sleep,
            true,
            |s| s.awake_allow_closed_display_sleep = !s.awake_allow_closed_display_sleep,
        ))
        .child(kit::switch_row(
            d,
            k,
            "awake-screen-saver",
            "Start the screen saver",
            Some(if set.awake_allow_display_sleep {
                "Only while the display is kept on".into()
            } else {
                format!("After {mins} min without input")
            }),
            set.awake_screen_saver,
            !set.awake_allow_display_sleep,
            |s| s.awake_screen_saver = !s.awake_screen_saver,
        ))
        .child({
            let r = kit::setting(
                k,
                "Screen saver after",
                None,
                kit::stepper(
                    k,
                    "awake-saver-mins",
                    &format!("{mins} min"),
                    96.0,
                    false,
                    (saver && mins > 5).then(|| {
                        kit::set(|s| {
                            s.awake_screen_saver_mins =
                                s.awake_screen_saver_mins.saturating_sub(5).max(5)
                        })
                    }),
                    (saver && mins < 240).then(|| {
                        kit::set(|s| {
                            s.awake_screen_saver_mins = (s.awake_screen_saver_mins + 5).min(240)
                        })
                    }),
                ),
            );
            if saver { r } else { r.opacity(0.45) }
        })
        .child(kit::switch_row(
            d,
            k,
            "awake-on-launch",
            "Start when Utilify opens",
            Some("An open-ended session at every launch".into()),
            set.awake_on_launch,
            true,
            |s| s.awake_on_launch = !s.awake_on_launch,
        ))
        .child(el().h(8.0))
        .child(kit::head(k, "Alerts"))
        .child(el().h(4.0))
        .child(kit::switch_row(
            d,
            k,
            "awake-notify-end",
            "Notify when a session ends",
            None,
            set.awake_notify_end,
            all,
            |s| s.awake_notify_end = !s.awake_notify_end,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-awake-ending",
            "Notify a minute before it ends",
            None,
            set.notify_awake_ending,
            all,
            |s| s.notify_awake_ending = !s.notify_awake_ending,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-lid-battery",
            "Notify if the lid shuts on battery",
            None,
            set.notify_lid_battery,
            all,
            |s| s.notify_lid_battery = !s.notify_lid_battery,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-low-battery",
            "Notify on low battery",
            Some(format!("Awake and at {low}% or less")),
            set.notify_low_battery_awake,
            all,
            |s| s.notify_low_battery_awake = !s.notify_low_battery_awake,
        ))
        .child({
            let r = kit::setting(
                k,
                "Low battery is",
                None,
                kit::stepper(
                    k,
                    "awake-low-battery",
                    &format!("{low}%"),
                    96.0,
                    false,
                    (low_on && low > 15).then(|| {
                        kit::set(|s| {
                            s.low_battery_pct = s.low_battery_pct.saturating_sub(5).max(15)
                        })
                    }),
                    (low_on && low < 50)
                        .then(|| kit::set(|s| s.low_battery_pct = (s.low_battery_pct + 5).min(50))),
                ),
            );
            if low_on { r } else { r.opacity(0.45) }
        })
}

fn full(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let on = s.awake.is_some();
    let inner = w - 32.0;
    let left_w = 272.0;
    let right_w = inner - left_w - 33.0;
    let mut about = vec![format::kept_awake(s.awake_total.as_secs())];
    if let (Some(a), Some(ago)) = (&s.awake, started_ago(d)) {
        about.insert(
            0,
            match a.activation {
                Activation::Manual => format!("started {ago}"),
                Activation::AtLaunch => format!("started at launch, {ago}"),
            },
        );
    }
    let scroll = |key: &str, w: f32, content: El| {
        col()
            .key(key)
            .w(w)
            .h_full()
            .min_h(0.0)
            .scroll(rune::ScrollSpec::default())
            .child(content)
    };
    col()
        .size(w, h)
        .padding(16.0)
        .gap(12.0)
        .child(full_header(
            d,
            k,
            Inst::Awake.digit(),
            "AWAKE",
            row()
                .gap(8.0)
                .center_y()
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        text(about.join(" · "))
                            .font(ty::SMALL)
                            .color(k.dim)
                            .truncate(),
                    ),
                )
                .child(kit::chip(k, if on { "holding" } else { "idle" }, on)),
        ))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(16.0)
                .child(scroll(
                    "awake-ways",
                    left_w,
                    col()
                        .w(left_w)
                        .gap(10.0)
                        .child(switch(d, k, "awake-switch", (left_w / 2.0) as i32, 30))
                        .child(
                            text(status(d))
                                .font(ty::STRONG)
                                .color(if on { k.accent } else { k.ink })
                                .truncate(),
                        )
                        .child(kit::rule(k))
                        .child(ways(d, k, left_w)),
                ))
                .child(el().w(1.0).h_full().fill(k.rule))
                .child(scroll("awake-options", right_w, options(d, k, right_w))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_stay_short() {
        assert_eq!(length(45), "45 min");
        assert_eq!(length(120), "2 h");
        assert_eq!(length(90), "1 h 30 m");
    }

    #[test]
    fn quick_lengths_are_distinct_modes() {
        for (i, (_, a)) in QUICK.iter().enumerate() {
            for (_, b) in &QUICK[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }
}
