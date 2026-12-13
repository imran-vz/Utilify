//! What isn't an instrument: the line of system state under the grid, the
//! rail's way to it, and the panel behind it with the general settings,
//! the health checks and anything that has gone wrong.

use super::draw;
use super::kit::{self, Tone};
use super::theme::{Ink, ty};
use super::{CONFIRM_FOR, Deck, GAP, MAIN, PAD, Panel, RAIL_W, SIZE, Undo, full_header};
use rune::{El, ScrollSpec, Tx, col, el, row, spacer, text};
use utilify_core::alerts::Thermal;
use utilify_core::format;
use utilify_core::health::{self, Health};
use utilify_core::settings::{INTERVALS_MS, Settings};

/// The key that opens the panel.
const DIGIT: char = '5';

/// Where the power comes from and how much is left.
fn power_words(d: &Deck, brief: bool) -> String {
    let p = &d.snap.power;
    if !p.has_battery {
        return "Mains power".into();
    }
    let mut parts = Vec::new();
    if let Some(pct) = p.percent {
        parts.push(format!("{pct}%"));
    }
    parts.push(
        if p.on_battery {
            "on battery"
        } else if p.charging {
            "charging"
        } else {
            "plugged in"
        }
        .to_string(),
    );
    if let (true, Some(mins)) = (p.on_battery, p.minutes_to_empty) {
        parts.push(format!("{} left", format::span_long(mins as u64 * 60)));
    }
    if p.low_power_mode && !brief {
        parts.push("low power".into());
    }
    parts.join(" · ")
}

fn thermal_words(t: Thermal) -> (&'static str, bool) {
    match t {
        Thermal::Nominal => ("nominal", false),
        Thermal::Fair => ("fair", false),
        Thermal::Serious => ("serious", true),
        Thermal::Critical => ("critical", true),
    }
}

/// The health checks in a few words, and whether that is an alarm.
fn health_words(d: &Deck) -> (String, bool) {
    let checks = &d.snap.health;
    let off = checks.iter().filter(|c| c.status != Health::Ok).count();
    match (checks.is_empty(), off) {
        (true, _) if d.snap.health_running => ("checking".into(), false),
        (true, _) => ("not checked yet".into(), false),
        (_, 0) => ("all checks pass".into(), false),
        (_, 1) => (
            "1 check needs a look".into(),
            health::overall(checks) == Health::Fail,
        ),
        (_, n) => (
            format!("{n} checks need a look"),
            health::overall(checks) == Health::Fail,
        ),
    }
}

fn battery(d: &Deck, k: &Ink) -> Option<El> {
    let p = &d.snap.power;
    let pct = p.percent.filter(|_| p.has_battery)?;
    let low = p.on_battery && pct <= d.snap.settings.low_battery_pct;
    Some(d.plates.plate(
        "sys/battery",
        2.0,
        13,
        7,
        pct,
        if low { k.accent } else { k.ink },
        |c| draw::battery(c, pct as f32 / 100.0),
    ))
}

/// One reading on the line: a small label and its value.
fn reading(k: &Ink, label: &str, value: String, alarm: bool) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(text(label.to_uppercase()).font(ty::HEAD).color(k.faint))
        .child(
            text(value)
                .font(ty::SMALL)
                .color(if alarm { k.accent } else { k.ink }),
        )
}

/// The line under the grid: power, thermal state, health and problems on
/// the left, the workbench and the system panel on the right.
pub(super) fn line(d: &Deck, k: &Ink) -> El {
    let s = &d.snap;
    let (thermal, hot) = thermal_words(s.thermal);
    let (health, unwell) = health_words(d);
    let mut state = row()
        .key("system-state")
        .role("button")
        .label("System: settings, health and problems")
        .h_full()
        .px(8.0)
        .gap(14.0)
        .center_y()
        .radius(kit::R_CONTROL)
        .hover_fill(k.face)
        .on_press(|d: &mut Deck| d.show(Panel::Settings));
    let mut power = row().gap(7.0).center_y();
    if let Some(b) = battery(d, k) {
        power = power.child(b);
    }
    state = state
        .child(
            power.child(
                text(power_words(d, !s.problems.is_empty() || unwell))
                    .font(ty::SMALL)
                    .color(k.ink),
            ),
        )
        .child(reading(k, "Thermal", thermal.into(), hot))
        .child(reading(k, "Health", health, unwell));
    if !s.problems.is_empty() {
        let n = s.problems.len();
        state = state.child(kit::chip(
            k,
            &if n == 1 {
                "1 problem".to_string()
            } else {
                format!("{n} problems")
            },
            true,
        ));
    }
    let mut out = row()
        .key("system-line")
        .absolute(PAD - 8.0, 440.0)
        .size(SIZE.0 - 2.0 * PAD + 8.0, 28.0)
        .gap(6.0)
        .center_y()
        .child(state)
        .child(spacer());
    if s.workbench_available {
        out = out.child(kit::button(
            k,
            "open-workbench",
            "Workbench",
            false,
            Some(kit::act(|_, _| crate::open_workbench())),
        ));
    }
    out.child(
        row()
            .key("open-system")
            .role("button")
            .label("System")
            .h(kit::CONTROL_H)
            .px(7.0)
            .gap(7.0)
            .center_y()
            .radius(kit::R_CONTROL)
            .border(1.0, k.ink)
            .hover_fill(k.lift)
            .child(kit::tag(d, k, DIGIT, "SYSTEM", 1.0, false))
            .on_press(|d: &mut Deck| d.show(Panel::Settings)),
    )
}

/// The rail's last slot: the way to the system panel, with anything wrong
/// counted on it.
pub(super) fn rail(d: &Deck, k: &Ink) -> El {
    let s = &d.snap;
    let here = d.panel == Panel::Settings;
    let (_, unwell) = health_words(d);
    let wrong = s.problems.len() + s.health.iter().filter(|c| c.status != Health::Ok).count();
    let mut slot = col()
        .key("rail/system")
        .role("button")
        .label("System: settings, health and problems")
        .absolute(PAD, 48.0 + 4.0 * 94.0)
        .size(RAIL_W, SIZE.1 - PAD - (48.0 + 4.0 * 94.0))
        .padding(8.0)
        .gap(6.0)
        .radius(kit::R_MODULE)
        .border(1.0, if here { k.accent } else { k.line })
        .child(kit::tag(d, k, DIGIT, "SYSTEM", 1.0, here));
    if !here {
        slot = slot
            .fill(k.face)
            .hover_border(k.dim)
            .on_press(|d: &mut Deck| d.show(Panel::Settings));
    }
    if wrong > 0 {
        slot = slot.child(
            text(if wrong == 1 {
                "1 to look at".to_string()
            } else {
                format!("{wrong} to look at")
            })
            .font(ty::NUM_SMALL)
            .color(if unwell || !s.problems.is_empty() {
                k.accent
            } else {
                k.dim
            }),
        );
    }
    slot
}

/// Things that went wrong outside any one instrument, each with a way to
/// put it away once read.
fn problems(d: &Deck, k: &Ink) -> Vec<El> {
    d.snap
        .problems
        .iter()
        .map(|p| {
            let id = p.id;
            let actions = if p.dismissable {
                vec![kit::button(
                    k,
                    &format!("dismiss-{id}"),
                    "Dismiss",
                    false,
                    Some(kit::act(move |d, _| d.run(move |m| m.clear_problem(id)))),
                )]
            } else {
                vec![]
            };
            kit::banner(
                k,
                if p.status == Health::Fail {
                    Tone::Alarm
                } else {
                    Tone::Note
                },
                &p.title,
                vec![kit::note(k, p.detail.clone())],
                actions,
            )
        })
        .collect()
}

fn general(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let set = &s.settings;
    let chosen = INTERVALS_MS
        .iter()
        .position(|ms| *ms == set.interval_ms)
        .unwrap_or(usize::MAX);
    let intervals = INTERVALS_MS
        .iter()
        .map(|&ms| {
            (
                format::interval(ms),
                Some(kit::act(move |d, _| {
                    d.run(move |m| m.update_settings(move |s| s.interval_ms = ms))
                })),
            )
        })
        .collect();
    let login = s.login;
    let armed = d.ui.reset_until.is_some();
    let mut out = col()
        .w(w)
        .child(kit::head(k, "General"))
        .child(el().h(4.0))
        .child(kit::setting(
            k,
            "Refresh every",
            None,
            kit::segmented(k, "interval", intervals, chosen).w(168.0),
        ))
        .child({
            let r = kit::setting(
                k,
                "Open at login",
                Some(match login {
                    Some(_) => "Start Utilify when you log in".into(),
                    None => "Not available for this copy of the app".to_string(),
                }),
                kit::toggle(
                    d,
                    k,
                    "launch-at-login",
                    "Open at login",
                    login == Some(true),
                    login.map(|_| kit::act(|d, _| d.run(crate::toggle_launch_at_login))),
                ),
            );
            if login.is_some() { r } else { r.opacity(0.45) }
        })
        .child(kit::switch_row(
            d,
            k,
            "notify-enabled",
            "Allow notifications",
            Some("Off silences every alert in the deck".into()),
            set.notify_enabled,
            true,
            |s| s.notify_enabled = !s.notify_enabled,
        ))
        .child(el().h(8.0))
        .child(kit::head(k, "Menu bar"))
        .child(el().h(4.0))
        .child(kit::switch_row(
            d,
            k,
            "menu-rates",
            "Network speeds",
            None,
            set.show_rates,
            true,
            |s| s.show_rates = !s.show_rates,
        ))
        .child(kit::switch_row(
            d,
            k,
            "menu-temp",
            "Temperature",
            Some("Pick the sensor under Thermal".into()),
            set.show_temp,
            true,
            |s| s.show_temp = !s.show_temp,
        ))
        .child(kit::switch_row(
            d,
            k,
            "menu-fan-rpm",
            "Fan speed",
            None,
            set.show_fan_rpm,
            true,
            |s| s.show_fan_rpm = !s.show_fan_rpm,
        ))
        .child(el().h(10.0));
    let mut buttons = row().w_full().gap(6.0);
    if s.workbench_available {
        buttons = buttons.child(kit::button(
            k,
            "settings-workbench",
            "Workbench",
            false,
            Some(kit::act(|_, _| crate::open_workbench())),
        ));
    }
    let reset = kit::act(|d, tx: &mut Tx| {
        if d.ui.reset_until.take().is_some() {
            let before = d.snap.settings.clone();
            d.run(|m| m.update_settings(|s| *s = Settings::default()));
            d.toast(tx, "Settings reset", Some(Undo::Settings(Box::new(before))));
        } else {
            d.ui.reset_until = Some(tx.clock() + CONFIRM_FOR.as_secs_f64());
            tx.wake_after(CONFIRM_FOR);
        }
    });
    buttons = buttons
        .child(if armed {
            kit::button_accent(k, "reset-settings", "Press again to reset", reset)
        } else {
            kit::button(k, "reset-settings", "Reset settings", false, Some(reset))
        })
        .child(spacer())
        .child(kit::button(
            k,
            "quit",
            "Quit",
            false,
            Some(kit::act(|_, tx: &mut Tx| tx.quit())),
        ));
    out = out.child(buttons);
    out
}

/// When the checks last ran, in words.
pub(super) fn checked_when(d: &Deck) -> String {
    let s = &d.snap;
    if s.health_running {
        "checking".to_string()
    } else {
        match s.health_at.map(|t| d.secs_since(t)) {
            Some(secs) if secs < 60 => "checked just now".into(),
            Some(secs) => format!("checked {} ago", format::span(secs)),
            None => String::new(),
        }
    }
}

fn checks(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let (words, unwell) = health_words(d);
    let when = checked_when(d);
    let mut out = col()
        .w(w)
        .gap(8.0)
        .child(kit::head_row(
            k,
            "Health",
            text(when).font(ty::NUM_SMALL).color(k.faint),
        ))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.0)
                .child(
                    el().grow(1.0).min_w(0.0).child(
                        text(words)
                            .font(ty::STRONG)
                            .color(if unwell { k.accent } else { k.ink })
                            .truncate(),
                    ),
                )
                .child(kit::button(
                    k,
                    "health-check",
                    "Check now",
                    false,
                    (!s.health_running).then(|| kit::act(|d, _| d.run(|m| m.run_health()))),
                )),
        );
    for c in &s.health {
        let (mark, tint) = match c.status {
            Health::Ok => ("✓", k.dim),
            Health::Warn => ("!", k.ink),
            Health::Fail => ("×", k.accent),
        };
        let mut words =
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(c.name.clone())
                        .font(ty::BODY)
                        .color(if c.status == Health::Fail {
                            k.accent
                        } else {
                            k.ink
                        }),
                );
        if !c.detail.is_empty() {
            words = words.child(text(c.detail.clone()).font(ty::SMALL).color(k.faint).wrap());
        }
        let mut line = row()
            .w_full()
            .gap(8.0)
            .child(el().w(14.0).h(16.0).center().child(d.plates.text(
                &format!("health/{}", c.id),
                2.0,
                mark,
                tint,
            )))
            .child(words);
        if let Some(fix) = c.fix {
            line = line.child(kit::button(
                k,
                &format!("fix-{}", c.id),
                if fix == health::FIX_REVEAL_DATA_DIR {
                    "Show in Finder"
                } else {
                    "Fix"
                },
                false,
                Some(kit::act(move |_, _| crate::run_health_fix(fix))),
            ));
        }
        out = out.child(line);
    }
    out
}

/// The system panel, where a zoomed instrument would sit.
pub(super) fn panel(d: &Deck, k: &Ink) -> El {
    let [x, y, w, h] = MAIN;
    let inner = w - 32.0;
    let left_w = 272.0;
    let right_w = inner - left_w - 2.0 * GAP - 1.0 - 8.0;
    let scroll = |key: &str, w: f32, content: El| {
        col()
            .key(key)
            .w(w)
            .h_full()
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(content)
    };
    let mut right = col().w(right_w).gap(10.0);
    for p in problems(d, k) {
        right = right.child(p);
    }
    right = right.child(checks(d, k, right_w));
    col()
        .key("system")
        .absolute(x, y)
        .size(w, h)
        .padding(16.0)
        .gap(12.0)
        .radius(kit::R_MODULE)
        .fill(k.face)
        .border(1.0, k.line)
        .clip_rounded(kit::R_MODULE)
        .child(full_header(
            d,
            k,
            DIGIT,
            "SYSTEM",
            text(format!(
                "{} {} · {}",
                utilify_core::PRODUCT_NAME,
                env!("CARGO_PKG_VERSION"),
                power_words(d, false)
            ))
            .font(ty::SMALL)
            .color(k.dim)
            .truncate(),
        ))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(GAP)
                .child(scroll("system-general", left_w, general(d, k, left_w)))
                .child(el().w(1.0).h_full().fill(k.rule))
                .child(scroll("system-health", right_w + 8.0, right)),
        )
}
