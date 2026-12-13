//! The thermal instrument: a temperature and each fan as level gauges, and
//! zoomed, fan control (per-fan Auto, Constant or a curve on a sensor),
//! the presets, and every temperature sensor.

use super::draw;
use super::kit::{self, Act, Tone};
use super::logic::{self, TEMP_MAX, TEMP_MIN, TEMP_STEP};
use super::theme::{Ink, ty};
use super::{Deck, Inst, Size, Undo, full_header, hash_debug, rail_name};
use crate::engine::Snapshot;
use rune::{El, ScrollSpec, Tx, col, el, row, spacer, text, text_input};
use std::hash::{Hash, Hasher};
use utilify_core::alerts::Thermal;
use utilify_core::fans::client::{HELPER_PLIST, INSTALL_COMMAND};
use utilify_core::fans::controller::{FanStatus, GUARD_RELEASE_C, HelperStatus};
use utilify_core::fans::{self, Active, Control, FanSettings};
use utilify_core::sensors::{self, Sensor};
use utilify_core::strip::rpm_level;

/// Readings older than this many seconds are flagged as stale.
const STALE_AFTER: u64 = 8;
/// Sensors at or above this show in the accent.
const HOT_C: f32 = 90.0;

/// What the elements depend on. The readings themselves (the temperature's
/// digits, the gauges, the fans' speeds, each sensor) are drawn live
/// ([`live`]), so only their shape counts here: how wide the digits are,
/// and whether a temperature is hot enough to change color.
pub(super) fn version(d: &Deck, size: Size, h: &mut impl Hasher) {
    let s = &d.snap;
    (d.digest.fan_settings, d.digest.system).hash(h);
    hash_debug(
        h,
        &(
            &s.fans.helper,
            &s.fans.error,
            s.fans.foreign,
            &s.fans.overheat,
            s.fans.taking_over,
        ),
    );
    freshness(d).hash(h);
    s.fans.read_at.is_some().hash(h);
    for f in &s.fans.fans {
        (&f.name, f.target.is_some(), f.info.manual).hash(h);
    }
    match size {
        Size::Tile | Size::Mini => {
            let temp = headline(s);
            temp.as_ref().map(|(name, c)| (name, *c >= HOT_C)).hash(h);
            draw::text_width(&reading(&temp)).hash(h);
            trouble(s).hash(h);
            s.fans.fastest_rpm().is_some().hash(h);
        }
        Size::Full => {
            for f in &s.fans.fans {
                hash_debug(h, &(&f.control, &f.issue));
                draw::text_width(&fan_rpm(f)).hash(h);
            }
            for x in &s.fans.sensors {
                (&x.id, &x.name, x.group, x.celsius >= HOT_C).hash(h);
            }
        }
    }
}

/// `61°`, or `--°` before the first reading.
fn reading(temp: &Option<(String, f32)>) -> String {
    match temp {
        Some((_, c)) => format!("{c:.0}°"),
        None => "--°".to_string(),
    }
}

/// The rail's fan line.
fn mini_rpm(s: &Snapshot) -> String {
    match s.fans.fastest_rpm() {
        Some(r) => format!("{r:.0} rpm"),
        None if s.fans.read_at.is_some() => "no fans".into(),
        None => "reading".into(),
    }
}

/// A fan's speed as its digits show it, zoomed.
fn fan_rpm(f: &FanStatus) -> String {
    format!("{:.0}", f.info.current)
}

/// The line under a fan's gauge: its range, and what holds it.
fn fan_caption(f: &FanStatus) -> String {
    let info = f.info;
    let mut caption = format!("{:.0} to {:.0} rpm", info.min, info.max);
    if let Some(t) = f.target {
        caption.push_str(&format!(" · target {t:.0}"));
    } else if info.manual {
        caption.push_str(" · held by another app");
    }
    caption
}

/// What a sensor curve follows reads now.
fn curve_now(list: &[Sensor], sensor_id: &str) -> String {
    sensors::find(list, sensor_id).map_or("sensor not found".to_string(), |s| {
        format!("now {:.1}°C", s.celsius)
    })
}

/// The zoomed header's line: how many fans and what drives them. The
/// temperature is in the rail beside it.
fn full_about(s: &Snapshot) -> String {
    let f = &s.fans;
    let count = match f.fans.len() {
        0 if f.read_at.is_some() => "no fans".to_string(),
        0 => "reading".to_string(),
        1 => "1 fan".to_string(),
        n => format!("{n} fans"),
    };
    format!("{count} · {}", s.fan_settings.active.label())
}

/// Fan card and sensor list widths, zoomed `w` wide.
fn full_columns(w: f32) -> (f32, f32) {
    (296.0, w - 32.0 - 296.0 - 17.0 - 8.0)
}

fn sensor_bar_paint(d: &Deck, x: &Sensor) {
    let on = (logic::temp_level(x.celsius) * 20.0).round() as i32;
    d.plates
        .paint(&format!("thermal/sensor/{}", x.id), 20, 2, on, |c| {
            draw::level_bar(c, 0, 0, 20, 2, on as f32 / 20.0)
        });
}

/// Draw what moves with every fan reading at `size`, `w` points wide.
pub(super) fn live(d: &Deck, size: Size, w: f32, _h: f32) {
    let s = &d.snap;
    let temp = headline(s);
    let celsius = temp.as_ref().map_or(0.0, |(_, c)| *c);
    match size {
        Size::Tile => {
            let tw = ((w - 24.0) / 2.0) as i32;
            d.plates.paint_text("thermal/tile/temp", &reading(&temp));
            temp_gauge_paint(d, "thermal/tile/gauge", celsius, tw, 4);
            for (i, f) in s.fans.fans.iter().take(2).enumerate() {
                d.texts.set(
                    &format!("thermal/tile/rpm{i}"),
                    &format!("{:.0} rpm", f.info.current),
                );
                fan_gauge_paint(d, &format!("thermal/tile/fan{i}"), f, tw, 3);
            }
        }
        Size::Mini => {
            let tw = ((w - 16.0) / 2.0) as i32;
            d.plates.paint_text("thermal/mini/temp", &reading(&temp));
            temp_gauge_paint(d, "thermal/mini/gauge", celsius, tw, 3);
            d.texts.set("thermal/mini/rpm", &mini_rpm(s));
        }
        Size::Full => {
            let (left_w, _) = full_columns(w);
            for f in &s.fans.fans {
                let i = f.info.index;
                d.plates
                    .paint_text(&format!("thermal/fan{i}/rpm"), &fan_rpm(f));
                fan_gauge_paint(
                    d,
                    &format!("thermal/fan{i}/gauge"),
                    f,
                    (left_w / 2.0) as i32,
                    4,
                );
                d.texts
                    .set(&format!("thermal/fan{i}/caption"), &fan_caption(f));
                if let Control::SensorCurve { sensor_id, .. } = &f.control {
                    d.texts.set(
                        &format!("thermal/fan{i}/now"),
                        &curve_now(&s.fans.sensors, sensor_id),
                    );
                }
            }
            for x in &s.fans.sensors {
                sensor_bar_paint(d, x);
                d.texts.set(
                    &format!("thermal/sensor/{}/c", x.id),
                    &format!("{:.1}°", x.celsius),
                );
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

/// The temperature the instrument leads with: the sensor the menu bar
/// shows, else the CPU average, else the hottest.
fn headline(s: &Snapshot) -> Option<(String, f32)> {
    let list = &s.fans.sensors;
    sensors::find(list, &s.settings.menu_temp_sensor)
        .map(|x| (x.name.clone(), x.celsius))
        .or_else(|| sensors::cpu_average(list).map(|c| ("CPU Core Average".into(), c)))
        .or_else(|| sensors::hottest(list).map(|x| (x.name.clone(), x.celsius)))
}

/// Fans held at or near their maximum: the rule the battery notification
/// uses.
fn forced_high(s: &Snapshot) -> bool {
    utilify_core::alerts::FanInputs::from_snapshot(&s.fans, &s.fan_settings.active).forced_high
}

/// The one thing wrong worth a line on the tile, most serious first, and
/// whether it is an alarm.
fn trouble(s: &Snapshot) -> Option<(&'static str, bool)> {
    let f = &s.fans;
    if f.overheat.is_some() {
        Some(("Too hot: fans on automatic", true))
    } else if matches!(f.helper, HelperStatus::Broken(_)) {
        Some(("Fan helper lost", true))
    } else if f.foreign {
        Some(("Another app has the fans", true))
    } else if s.power.on_battery && forced_high(s) {
        Some(("Running high on battery", true))
    } else if f.taking_over {
        Some(("Taking over the fans", false))
    } else {
        None
    }
}

fn thermal_chip(k: &Ink, t: Thermal) -> El {
    match t {
        Thermal::Nominal => kit::chip(k, "nominal", false),
        Thermal::Fair => kit::chip(k, "fair", false),
        Thermal::Serious => kit::chip(k, "serious", true),
        Thermal::Critical => kit::chip(k, "critical", true),
    }
}

/// A fan's speed between its limits, with a notch at its target.
fn fan_gauge_paint(d: &Deck, id: &str, f: &FanStatus, tw: i32, th: i32) {
    let range = Some((f.info.min, f.info.max));
    let on = (rpm_level(f.info.current, range) * tw as f32).round() as i32;
    let mark = f
        .target
        .map(|t| (rpm_level(t, range) * (tw - 1) as f32).round() as i32);
    d.plates.paint(id, tw, th, (on, mark), |c| {
        let level = on as f32 / tw as f32;
        match mark {
            Some(m) => draw::level_bar_marked(c, 0, 0, tw, th, level, m as f32 / (tw - 1) as f32),
            None => draw::level_bar(c, 0, 0, tw, th, level),
        }
    });
}

fn fan_gauge(d: &Deck, k: &Ink, id: &str, f: &FanStatus, tw: i32, th: i32) -> El {
    fan_gauge_paint(d, id, f, tw, th);
    d.plates.show(id, 2.0, tw, th, k.heat)
}

fn temp_gauge_paint(d: &Deck, id: &str, celsius: f32, tw: i32, th: i32) {
    let on = (logic::temp_level(celsius) * tw as f32).round() as i32;
    d.plates.paint(id, tw, th, on, |c| {
        draw::level_bar(c, 0, 0, tw, th, on as f32 / tw as f32)
    });
}

fn temp_gauge(d: &Deck, k: &Ink, id: &str, celsius: f32, tw: i32, th: i32) -> El {
    temp_gauge_paint(d, id, celsius, tw, th);
    let tint = if celsius >= HOT_C { k.accent } else { k.heat };
    d.plates.show(id, 2.0, tw, th, tint)
}

/// The switch: full blast one way, automatic the other. Anything else in
/// force (a preset, per-fan controls) shows on the automatic side under its
/// own name, and one press from there is full blast.
fn switch(d: &Deck, k: &Ink, key: &str, tw: i32, th: i32) -> El {
    let s = &d.snap;
    let on = s.fan_settings.active == Active::FullBlast;
    let label = match &s.fan_settings.active {
        Active::FullBlast => "FULL",
        Active::Automatic => "AUTO",
        _ => "CUSTOM",
    };
    // Letting go is always allowed; taking over needs the helper.
    let enabled = on || s.fans.helper.is_ready();
    let plate = d
        .plates
        .plate(
            &format!("thermal/switch/{tw}x{th}"),
            2.0,
            tw,
            th,
            (on, label),
            if on { k.accent } else { k.ink },
            |c| draw::switch_labelled(c, tw, th, on, label),
        )
        .key(key)
        .role("switch")
        .label("Full blast")
        .checked(on);
    if enabled {
        let flip = set_active(if on {
            Active::Automatic
        } else {
            Active::FullBlast
        });
        plate.on_press(move |d: &mut Deck, tx: &mut Tx| flip(d, tx))
    } else {
        plate.opacity(0.45)
    }
}

fn tile(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let tw = ((w - 24.0) / 2.0) as i32;
    let mut body = col().size(w, h).padding(12.0).gap(10.0).child(
        row()
            .w_full()
            .h(11.0)
            .center_y()
            .child(kit::tag(d, k, Inst::Thermal.digit(), "THERMAL", 1.0, false))
            .child(spacer())
            .child(thermal_chip(k, s.thermal)),
    );
    let temp = headline(s);
    let reading = reading(&temp);
    let hot = temp.as_ref().is_some_and(|(_, c)| *c >= HOT_C);
    body = body
        .child(
            row()
                .w_full()
                .items_end()
                .gap(10.0)
                .child(d.plates.text(
                    "thermal/tile/temp",
                    4.0,
                    &reading,
                    if hot { k.accent } else { k.ink },
                ))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(
                            text(temp.as_ref().map_or("Reading sensors", |(n, _)| n.as_str()))
                                .font(ty::SMALL)
                                .color(k.dim)
                                .truncate(),
                        )
                        .child(match trouble(s) {
                            Some((what, alarm)) => text(what)
                                .font(ty::SMALL)
                                .color(if alarm { k.accent } else { k.dim })
                                .truncate(),
                            None => text(s.fan_settings.active.label())
                                .font(ty::SMALL)
                                .color(k.faint)
                                .truncate(),
                        }),
                ),
        )
        .child(temp_gauge(
            d,
            k,
            "thermal/tile/gauge",
            temp.map_or(0.0, |(_, c)| c),
            tw,
            4,
        ));
    let fans = &s.fans.fans;
    if fans.is_empty() {
        body = body.child(
            text(if s.fans.read_at.is_some() {
                "No fans in this Mac"
            } else {
                "Reading the fans"
            })
            .font(ty::SMALL)
            .color(k.faint),
        );
    }
    for (i, f) in fans.iter().take(2).enumerate() {
        body = body.child(
            col()
                .w_full()
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .items_end()
                        .child(text(f.name.clone()).font(ty::SMALL).color(k.dim))
                        .child(spacer())
                        .child({
                            let id = format!("thermal/tile/rpm{i}");
                            let rpm = format!("{:.0} rpm", f.info.current);
                            d.texts.bind(&id, &rpm, kit::num(k, rpm.clone()))
                        }),
                )
                .child(fan_gauge(d, k, &format!("thermal/tile/fan{i}"), f, tw, 3)),
        );
    }
    if !fans.is_empty() {
        body = body
            .child(spacer())
            .child(switch(d, k, "thermal-switch", tw, 15));
    }
    body
}

fn mini(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let tw = ((w - 16.0) / 2.0) as i32;
    let temp = headline(s);
    let alarm =
        trouble(s).is_some_and(|(_, a)| a) || temp.as_ref().is_some_and(|(_, c)| *c >= HOT_C);
    let rpm = mini_rpm(s);
    col()
        .padding(8.0)
        .gap(7.0)
        .child(kit::tag(
            d,
            k,
            Inst::Thermal.digit(),
            rail_name(Inst::Thermal),
            1.0,
            false,
        ))
        .child(
            d.plates.text(
                "thermal/mini/temp",
                2.0,
                &temp
                    .as_ref()
                    .map_or("--°".to_string(), |(_, c)| format!("{c:.0}°")),
                if alarm { k.accent } else { k.ink },
            ),
        )
        .child(temp_gauge(
            d,
            k,
            "thermal/mini/gauge",
            temp.map_or(0.0, |(_, c)| c),
            tw,
            3,
        ))
        .child(d.texts.bind(
            "thermal/mini/rpm",
            &rpm,
            text(rpm.clone()).font(ty::NUM_SMALL).color(k.dim),
        ))
}

/// Why fan control isn't available, what else is going on, and what to do.
fn banners(d: &Deck, k: &Ink) -> Vec<El> {
    let s = &d.snap;
    let f = &s.fans;
    let note = |t: &str| kit::note(k, t);
    let mut out = vec![];
    match &f.helper {
        HelperStatus::Ready => {}
        HelperStatus::Unknown => out.push(kit::banner(
            k,
            Tone::Note,
            "Checking the fan helper",
            vec![note("Speeds and temperatures show either way.")],
            vec![],
        )),
        HelperStatus::Unsupported => out.push(kit::banner(
            k,
            Tone::Note,
            "Fan control needs an Apple Silicon Mac",
            vec![note("On this Mac, fan speeds are read-only.")],
            vec![],
        )),
        HelperStatus::NotInstalled => out.push(kit::banner(
            k,
            Tone::Note,
            "Install the fan helper to set speeds",
            vec![
                note(
                    "Setting fan speeds needs Utilify's small root helper. Run the \
                     installer from the Utilify source folder; it asks for your password \
                     once. Until then, speeds and temperatures are read-only.",
                ),
                kit::command(k, "copy-install", INSTALL_COMMAND),
            ],
            vec![],
        )),
        HelperStatus::NotRunning => out.push(kit::banner(
            k,
            Tone::Note,
            "The fan helper isn't running",
            vec![
                note("It's installed but not answering. Start it with this, or run the installer again:"),
                kit::command(
                    k,
                    "copy-bootstrap",
                    &format!("sudo launchctl bootstrap system {HELPER_PLIST}"),
                ),
            ],
            vec![],
        )),
        HelperStatus::PermissionDenied => out.push(kit::banner(
            k,
            Tone::Note,
            "Fan control is for admin users",
            vec![note(
                "The fan helper only takes requests from administrators of this Mac. \
                 Sign in as an admin, or ask one to make you one.",
            )],
            vec![],
        )),
        HelperStatus::Broken(e) => out.push(kit::banner(
            k,
            Tone::Alarm,
            "Lost the connection to the fan helper",
            vec![
                kit::note(k, e.clone()),
                note("The fans are back on automatic. Utilify is reconnecting."),
            ],
            vec![],
        )),
    }
    if let Some(o) = &f.overheat {
        out.push(kit::banner(
            k,
            Tone::Alarm,
            "Too hot: fans on automatic",
            vec![kit::note(
                k,
                format!(
                    "{} reached {:.0}°C. The system runs the fans until it's below \
                     {GUARD_RELEASE_C:.0}°C, then your settings come back.",
                    o.sensor, o.celsius
                ),
            )],
            vec![],
        ));
    }
    if f.taking_over {
        out.push(kit::banner(
            k,
            Tone::Note,
            "Taking over the fans",
            vec![note(
                "macOS hands the fans over in a few seconds, or up to twenty right after \
                 it took them back. Your settings apply once it does.",
            )],
            vec![],
        ));
    }
    if f.foreign {
        out.push(kit::banner(
            k,
            Tone::Alarm,
            "Another app is controlling the fans",
            vec![note(
                "A fan tool such as Macs Fan Control holds them in manual mode. Quit it, \
                 or set it to automatic, before using fan control here.",
            )],
            vec![],
        ));
    }
    if let Some(e) = &f.error {
        out.push(kit::banner(
            k,
            Tone::Alarm,
            "The fan helper refused the change",
            vec![kit::note(k, e.clone())],
            vec![],
        ));
    }
    if s.power.on_battery && forced_high(s) {
        let pct = s
            .power
            .percent
            .map(|p| format!(" ({p}%)"))
            .unwrap_or_default();
        out.push(kit::banner(
            k,
            Tone::Alarm,
            &format!("Fans are running high on battery{pct}"),
            vec![note(
                "Full speed drains the battery faster. Utilify reminds you \
                 every hour while it lasts.",
            )],
            vec![kit::button(
                k,
                "battery-fans-auto",
                "Set to automatic",
                false,
                Some(set_active(Active::Automatic)),
            )],
        ));
    }
    out
}

fn set_active(active: Active) -> Act {
    kit::act(move |d, _| {
        let active = active.clone();
        d.run(move |m| m.update_fan_settings(move |s, _| s.active = active));
    })
}

fn set_control(index: u8, control: Control) -> Act {
    kit::act(move |d, _| {
        let control = control.clone();
        d.run(move |m| m.update_fan_settings(move |s, fans| s.set_control(fans, index, control)));
    })
}

/// Constant, starting from the fan's speed when pressed, to the nearest
/// step.
fn constant_from_now(index: u8) -> Act {
    kit::act(move |d, tx| {
        let Some(info) = d
            .snap
            .fans
            .fans
            .iter()
            .map(|f| f.info)
            .find(|i| i.index == index)
        else {
            return;
        };
        let start =
            (info.current.clamp(info.min, info.max) / logic::RPM_STEP).round() * logic::RPM_STEP;
        set_control(index, Control::Constant(start.clamp(info.min, info.max)))(d, tx);
    })
}

/// A starting curve: CPU Core Average when there is one.
fn default_curve(list: &[Sensor]) -> Control {
    let id = sensors::find(list, sensors::CPU_AVERAGE_ID)
        .or(list.first())
        .map_or(sensors::CPU_AVERAGE_ID.to_string(), |s| s.id.clone());
    Control::SensorCurve {
        sensor_id: id,
        from_c: fans::DEFAULT_FROM_C,
        to_c: fans::DEFAULT_TO_C,
    }
}

/// One fan: its speed on a gauge, how it's driven, and the controls for
/// that.
fn fan_card(d: &Deck, k: &Ink, f: &FanStatus, list: &[Sensor], ready: bool, w: f32) -> El {
    let i = f.info.index;
    let info = f.info;
    let mode = match f.control {
        Control::Auto => 0,
        Control::Constant(_) => 1,
        Control::SensorCurve { .. } => 2,
    };
    let choices = [
        set_control(i, Control::Auto),
        constant_from_now(i),
        set_control(i, default_curve(list)),
    ];
    let segments = ["Auto", "Constant", "Sensor"]
        .iter()
        .zip(choices)
        .map(|(label, act)| (label.to_string(), ready.then_some(act)))
        .collect();
    let half = (w - 8.0) / 2.0;
    let mut card = col()
        .w(w)
        .gap(7.0)
        .child(
            row()
                .w_full()
                .items_end()
                .gap(6.0)
                .child(text(f.name.clone()).font(ty::STRONG).color(k.ink))
                .child(spacer())
                .child(d.plates.show(
                    &format!("thermal/fan{i}/rpm"),
                    2.0,
                    draw::text_width(&fan_rpm(f)),
                    draw::GLYPH_H,
                    k.ink,
                ))
                .child(text("rpm").font(ty::NUM_SMALL).color(k.dim)),
        )
        .child(fan_gauge(
            d,
            k,
            &format!("thermal/fan{i}/gauge"),
            f,
            (w / 2.0) as i32,
            4,
        ))
        .child(d.texts.bind(
            &format!("thermal/fan{i}/caption"),
            &fan_caption(f),
            text(fan_caption(f)).font(ty::NUM_SMALL).color(k.faint),
        ));
    let mut controls =
        col()
            .w_full()
            .gap(7.0)
            .child(kit::segmented(k, &format!("fan{i}-mode"), segments, mode));
    match &f.control {
        Control::Auto => {}
        Control::Constant(value) => {
            let step = |up| {
                logic::rpm_step(*value, info.min, info.max, up)
                    .filter(|_| ready)
                    .map(|v| set_control(i, Control::Constant(v)))
            };
            controls = controls.child(kit::setting(
                k,
                "Speed",
                None,
                kit::stepper(
                    k,
                    &format!("fan{i}-rpm"),
                    &format!("{value:.0} rpm"),
                    half,
                    false,
                    step(false),
                    step(true),
                ),
            ));
        }
        Control::SensorCurve {
            sensor_id,
            from_c,
            to_c,
        } => {
            let (from_c, to_c) = (*from_c, *to_c);
            let found = sensors::find(list, sensor_id);
            let name = found.map_or(sensor_id.clone(), |s| s.name.clone());
            let pick = |up| {
                logic::cycle(list, sensor_id, up)
                    .filter(|_| ready)
                    .map(|s| {
                        set_control(
                            i,
                            Control::SensorCurve {
                                sensor_id: s.id.clone(),
                                from_c,
                                to_c,
                            },
                        )
                    })
            };
            let curve = |from: f32, to: f32| {
                set_control(
                    i,
                    Control::SensorCurve {
                        sensor_id: sensor_id.clone(),
                        from_c: from,
                        to_c: to,
                    },
                )
            };
            let ok = |v: f32| ready && (TEMP_MIN..=TEMP_MAX).contains(&v);
            let from_minus = ok(from_c - TEMP_STEP).then(|| curve(from_c - TEMP_STEP, to_c));
            let from_plus = (ok(from_c + TEMP_STEP) && from_c + TEMP_STEP < to_c)
                .then(|| curve(from_c + TEMP_STEP, to_c));
            let to_minus = (ok(to_c - TEMP_STEP) && to_c - TEMP_STEP > from_c)
                .then(|| curve(from_c, to_c - TEMP_STEP));
            let to_plus = ok(to_c + TEMP_STEP).then(|| curve(from_c, to_c + TEMP_STEP));
            let labelled = |label: &str, stepper: El| {
                col()
                    .w(half)
                    .gap(3.0)
                    .child(text(label).font(ty::SMALL).color(k.faint))
                    .child(stepper)
            };
            controls = controls
                .child(
                    row()
                        .w_full()
                        .child(text("Follows").font(ty::SMALL).color(k.faint))
                        .child(spacer())
                        .child(
                            d.texts.bind(
                                &format!("thermal/fan{i}/now"),
                                &curve_now(list, sensor_id),
                                text(curve_now(list, sensor_id))
                                    .font(ty::NUM_SMALL)
                                    .color(k.faint),
                            ),
                        ),
                )
                .child(kit::stepper(
                    k,
                    &format!("fan{i}-sensor"),
                    &logic::short(&name),
                    w,
                    true,
                    pick(false),
                    pick(true),
                ))
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(labelled(
                            "Slowest up to",
                            kit::stepper(
                                k,
                                &format!("fan{i}-from"),
                                &format!("{from_c:.0}°C"),
                                half,
                                false,
                                from_minus,
                                from_plus,
                            ),
                        ))
                        .child(labelled(
                            "Fastest from",
                            kit::stepper(
                                k,
                                &format!("fan{i}-to"),
                                &format!("{to_c:.0}°C"),
                                half,
                                false,
                                to_minus,
                                to_plus,
                            ),
                        )),
                );
        }
    }
    if !ready {
        controls = controls.opacity(0.45);
    }
    card = card.child(controls);
    if let Some(issue) = &f.issue {
        card = card.child(text(issue.clone()).font(ty::SMALL).color(k.accent).wrap());
    }
    card
}

/// Save (or rename to) the name typed in the preset field. The name is
/// tried against the settings as last seen, so a bad one is turned down
/// here, with a reason, before anything is sent.
pub(super) fn save_preset(d: &mut Deck) {
    let name = d.ui.preset_name.text.trim().to_string();
    let renaming = d.ui.renaming.clone();
    let infos: Vec<utilify_smc::FanInfo> = d.snap.fans.fans.iter().map(|f| f.info).collect();
    let mut trial = d.snap.fan_settings.clone();
    let ok = match &renaming {
        Some(from) => trial.rename_preset(from, &name),
        None => trial.save_preset(&infos, &name),
    };
    if !ok {
        d.ui.preset_hint = Some(FanSettings::preset_name_problem(&name));
        return;
    }
    d.run(move |m| {
        m.update_fan_settings(move |f, fans| match &renaming {
            Some(from) => {
                f.rename_preset(from, &name);
            }
            None => {
                f.save_preset(fans, &name);
            }
        })
    });
    d.ui.renaming = None;
    d.ui.preset_hint = None;
    d.ui.preset_name.clear();
}

/// Automatic, Full blast, Custom (while it's in use) and the user's
/// presets, with save, rename and delete.
fn presets(d: &Deck, k: &Ink, ready: bool, w: f32) -> El {
    let s = &d.snap;
    let active = &s.fan_settings.active;
    let line = |key: String, title: &str, detail: &str, this: Active, enabled: bool| {
        let chosen = *active == this;
        let mut r = row()
            .key(key)
            .role("button")
            .label(title)
            .checked(chosen)
            .grow(1.0)
            .min_w(0.0)
            .h(24.0)
            .px(6.0)
            .gap(8.0)
            .center_y()
            .radius(kit::R_CONTROL)
            .fill(if chosen { k.ink } else { k.face })
            .child(
                text(title)
                    .font(ty::BODY)
                    .color(if chosen { k.ground } else { k.ink })
                    .truncate(),
            )
            .child(spacer())
            .child(
                text(detail)
                    .font(ty::SMALL)
                    .color(if chosen { k.ground } else { k.faint }),
            );
        if enabled && !chosen {
            let a = set_active(this);
            r = r
                .hover_fill(k.lift)
                .on_press(move |d: &mut Deck, tx: &mut Tx| a(d, tx));
        } else if !chosen {
            r = r.opacity(0.45);
        }
        r
    };
    let mut list = col()
        .w(w)
        .gap(2.0)
        // Automatic is always allowed: it's how to let go.
        .child(line(
            "preset-auto".into(),
            "Automatic",
            "the system decides",
            Active::Automatic,
            true,
        ))
        .child(line(
            "preset-full".into(),
            "Full blast",
            "every fan at its fastest",
            Active::FullBlast,
            ready,
        ));
    if *active == Active::Custom {
        list = list.child(line(
            "preset-custom".into(),
            "Custom",
            "save it to keep it",
            Active::Custom,
            ready,
        ));
    }
    for (i, p) in s.fan_settings.presets.iter().enumerate() {
        let (rename, delete) = (p.name.clone(), p.name.clone());
        list = list.child(
            row()
                .w_full()
                .gap(4.0)
                .center_y()
                .child(line(
                    format!("preset-user-{i}"),
                    &p.name,
                    "",
                    Active::Preset(p.name.clone()),
                    ready,
                ))
                .child(kit::button(
                    k,
                    &format!("preset-rename-{i}"),
                    "Rename",
                    false,
                    Some(kit::act(move |d, tx: &mut Tx| {
                        d.ui.renaming = Some(rename.clone());
                        d.ui.preset_hint = None;
                        d.ui.preset_name = rune::TextEdit::new(rename.clone());
                        d.ui.preset_name.focused = true;
                        tx.focus("preset-name", false);
                    })),
                ))
                .child(kit::button(
                    k,
                    &format!("preset-delete-{i}"),
                    "Delete",
                    false,
                    Some(kit::act(move |d, tx: &mut Tx| {
                        // Deleting is instant; the toast's Undo puts it back.
                        let before = d.snap.fan_settings.clone();
                        let name = delete.clone();
                        d.run(move |m| m.update_fan_settings(move |s, _| s.delete_preset(&name)));
                        d.toast(
                            tx,
                            format!("Deleted \"{delete}\""),
                            Some(Undo::Fans(Box::new(before))),
                        );
                    })),
                )),
        );
    }
    let renaming = d.ui.renaming.clone();
    let field = el()
        .grow(1.0)
        .min_w(0.0)
        .h(kit::CONTROL_H)
        .px(7.0)
        .center_y()
        .radius(kit::R_CONTROL)
        .border(1.0, k.line)
        .child(
            text_input(&d.ui.preset_name, ty::BODY)
                .key("preset-name")
                .label("Preset name")
                .single_line()
                .grow(1.0)
                .color(k.ink)
                .caret(k.ink, k.line)
                .placeholder("Preset name", k.faint)
                .on_edit(|d: &mut Deck| &mut d.ui.preset_name)
                .on_submit(|d: &mut Deck, _: &mut Tx| save_preset(d)),
        );
    let mut editor = row().w_full().gap(6.0).child(field).child(kit::button(
        k,
        "preset-save",
        if renaming.is_some() { "Rename" } else { "Save" },
        true,
        Some(kit::act(|d, _| save_preset(d))),
    ));
    if renaming.is_some() {
        editor = editor.child(kit::button(
            k,
            "preset-cancel",
            "Cancel",
            false,
            Some(kit::act(|d, _| {
                d.ui.renaming = None;
                d.ui.preset_hint = None;
                d.ui.preset_name.clear();
            })),
        ));
    }
    let hint = d.ui.preset_hint.clone().unwrap_or_else(|| match &renaming {
        Some(name) => format!("New name for {name}"),
        None => "Saves how the fans are set now as a preset".into(),
    });
    col()
        .w(w)
        .gap(7.0)
        .child(kit::head(k, "Presets"))
        .child(list)
        .child(editor)
        .child(
            text(hint)
                .font(ty::SMALL)
                .color(if d.ui.preset_hint.is_some() {
                    k.accent
                } else {
                    k.faint
                }),
        )
}

/// How fresh the sensor readings are: `None` before the first, else their
/// age in seconds once that is worth saying.
fn freshness(d: &Deck) -> Option<Option<u64>> {
    d.snap
        .fans
        .read_at
        .map(|t| Some(d.secs_since(t)).filter(|a| *a > STALE_AFTER))
}

/// Every sensor, by group. Pressing one puts it in the menu bar.
fn sensor_list(d: &Deck, k: &Ink, w: f32) -> El {
    let s = &d.snap;
    let list = &s.fans.sensors;
    let fresh = match freshness(d) {
        Some(Some(age)) => kit::chip(k, &format!("stale, {age} s old"), true),
        Some(None) => kit::chip(k, "live", false),
        None => kit::chip(k, "reading", false),
    };
    let mut out = col()
        .w(w)
        .gap(2.0)
        .child(kit::head_row(k, "Temperatures", fresh))
        .child(el().h(3.0));
    if list.is_empty() {
        let (title, detail) = if s.fans.read_at.is_some() {
            (
                "No temperature sensors",
                "This Mac doesn't report any that Utilify can read.",
            )
        } else {
            ("Reading sensors", "The first reading takes a moment.")
        };
        return out.child(kit::empty(d, k, "sensors", w, 120.0, title, detail));
    }
    let mut group = None;
    for x in list {
        if group != Some(x.group) {
            if group.is_some() {
                out = out.child(el().h(5.0));
            }
            group = Some(x.group);
            out = out.child(text(x.group.label()).font(ty::STRONG).color(k.dim));
        }
        let hot = x.celsius >= HOT_C;
        let pinned = s.settings.show_temp && x.id == s.settings.menu_temp_sensor;
        let id = x.id.clone();
        let mut line = row()
            .key(format!("sensor/{}", x.id))
            .role("button")
            .label(format!("{}: show in the menu bar", x.name))
            .w_full()
            .h(19.0)
            .px(4.0)
            .gap(6.0)
            .center_y()
            .radius(2.0)
            .hover_fill(k.lift)
            .child(
                el().grow(1.0)
                    .min_w(0.0)
                    .child(text(x.name.clone()).font(ty::SMALL).color(k.ink).truncate()),
            );
        if pinned {
            line = line.child(text("MENU").font(ty::HEAD).color(k.accent));
        }
        line = line
            .child({
                sensor_bar_paint(d, x);
                d.plates.show(
                    &format!("thermal/sensor/{}", x.id),
                    2.0,
                    20,
                    2,
                    if hot { k.accent } else { k.heat },
                )
            })
            .child(
                el().w(40.0).justify_end().child(
                    d.texts.bind(
                        &format!("thermal/sensor/{}/c", x.id),
                        &format!("{:.1}°", x.celsius),
                        text(format!("{:.1}°", x.celsius))
                            .font(ty::NUM)
                            .color(if hot { k.accent } else { k.ink }),
                    ),
                ),
            )
            .on_press(move |d: &mut Deck| {
                let id = id.clone();
                d.run(move |m| {
                    m.update_settings(move |s| {
                        s.menu_temp_sensor = id;
                        s.show_temp = true;
                    })
                });
            });
        out = out.child(line);
    }
    out.child(el().h(4.0)).child(
        text("Press a sensor to show it in the menu bar.")
            .font(ty::SMALL)
            .color(k.faint)
            .wrap(),
    )
}

fn prefs(d: &Deck, k: &Ink, w: f32) -> El {
    let set = &d.snap.settings;
    let all = set.notify_enabled;
    let menu_sensor = sensors::find(&d.snap.fans.sensors, &set.menu_temp_sensor)
        .map(|x| x.name.clone())
        .unwrap_or_else(|| {
            if set.menu_temp_sensor == sensors::CPU_AVERAGE_ID {
                "CPU Core Average".into()
            } else {
                set.menu_temp_sensor.clone()
            }
        });
    col()
        .w(w)
        .gap(1.0)
        .child(kit::head(k, "Menu bar and alerts"))
        .child(el().h(4.0))
        .child(kit::switch_row(
            d,
            k,
            "show-temp",
            "Show temperature",
            Some(menu_sensor),
            set.show_temp,
            true,
            |s| s.show_temp = !s.show_temp,
        ))
        .child(kit::switch_row(
            d,
            k,
            "show-fan-rpm",
            "Show fan speed",
            Some("The fastest fan, in rpm".into()),
            set.show_fan_rpm,
            true,
            |s| s.show_fan_rpm = !s.show_fan_rpm,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-thermal",
            "Notify on thermal pressure",
            Some("macOS is slowing the Mac to cool it".into()),
            set.notify_thermal,
            all,
            |s| s.notify_thermal = !s.notify_thermal,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-overheat",
            "Notify on overheating",
            Some("The guard put the fans back on automatic".into()),
            set.notify_fan_overheat,
            all,
            |s| s.notify_fan_overheat = !s.notify_fan_overheat,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-helper",
            "Notify when the helper is lost",
            Some("Fan control stopped while you had it set".into()),
            set.notify_fan_helper,
            all,
            |s| s.notify_fan_helper = !s.notify_fan_helper,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-foreign",
            "Notify when another app takes the fans",
            Some("Such as Macs Fan Control".into()),
            set.notify_foreign_fans,
            all,
            |s| s.notify_foreign_fans = !s.notify_foreign_fans,
        ))
        .child(kit::switch_row(
            d,
            k,
            "notify-fans-battery",
            "Notify at full speed on battery",
            Some("After 10 min, then every hour".into()),
            set.notify_fans_battery,
            all,
            |s| s.notify_fans_battery = !s.notify_fans_battery,
        ))
}

fn full(d: &Deck, k: &Ink, w: f32, h: f32) -> El {
    let s = &d.snap;
    let f = &s.fans;
    let ready = f.helper.is_ready();
    let (left_w, right_w) = full_columns(w);
    let mut left = col().w(left_w).gap(12.0);
    if f.fans.is_empty() {
        let (title, detail) = if f.read_at.is_some() {
            (
                "No fans",
                "This Mac is fanless, or doesn't report its fans.",
            )
        } else {
            ("Reading the fans", "The first reading takes a moment.")
        };
        left = left.child(kit::empty(d, k, "fans", left_w, 96.0, title, detail));
    }
    for (n, fan) in f.fans.iter().enumerate() {
        if n == 0 {
            left = left.child(switch(d, k, "thermal-switch", (left_w / 2.0) as i32, 22));
        } else {
            left = left.child(kit::rule(k));
        }
        left = left.child(fan_card(d, k, fan, &f.sensors, ready, left_w));
    }
    left = left
        .child(kit::rule(k))
        .child(presets(d, k, ready, left_w))
        .child(kit::rule(k))
        .child(prefs(d, k, left_w));
    let mut page = col().size(w, h).padding(16.0).gap(12.0).child(full_header(
        d,
        k,
        Inst::Thermal.digit(),
        "THERMAL",
        row()
            .gap(8.0)
            .center_y()
            .child(
                el().grow(1.0)
                    .min_w(0.0)
                    .child(text(full_about(s)).font(ty::SMALL).color(k.dim).truncate()),
            )
            .child(thermal_chip(k, s.thermal)),
    ));
    let notices = banners(d, k);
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
    // The notices ride at the top of the left column, so a long one never
    // pushes the controls off the deck.
    let mut left_all = col().w(left_w).gap(12.0);
    for b in notices {
        left_all = left_all.child(b);
    }
    left_all = left_all.child(left);
    page = page.child(
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(8.0)
            .child(scroll("thermal-controls", left_w, left_all))
            .child(el().w(1.0).h_full().fill(k.rule))
            .child(scroll(
                "thermal-sensors",
                right_w,
                sensor_list(d, k, right_w),
            )),
    );
    page
}
