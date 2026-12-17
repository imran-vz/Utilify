//! The menu-bar status item: a dithered strip (temperature and fan speed,
//! the two rates, a graph of recent traffic over the storage bar), a
//! tooltip with the numbers, and a menu with the preferences, keep awake
//! and fans.
//!
//! Left click toggles the deck; right click opens the menu.
//!
//! Drawing goes around AppKit. Giving a status item a new image makes
//! AppKit redraw its button and every copy of it on other displays, about
//! 9 ms of CPU each time. Instead the item holds a blank image of the right
//! width, and the strip is a Core Animation layer laid over it whose
//! contents are swapped: the window server composites it and the app does
//! next to nothing. See [`layers`].
//!
//! The menu is built when it opens ([`TrayEvent::MenuOpened`]), from the
//! model as it is then, so a tick never touches it.

use crate::engine::Model;
use crate::system;
use rune::{Tray, TrayIcon, TrayItem, TraySpec};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use utilify_core::awake::{self, KeepAwake, Mode};
use utilify_core::dither::Canvas;
use utilify_core::fans::controller::{FanStatus, HelperStatus};
use utilify_core::fans::service::FanSnapshot;
use utilify_core::fans::{Active, Control, FanSettings};
use utilify_core::format;
use utilify_core::monitor::Monitor;
use utilify_core::sensors;
use utilify_core::settings::{INTERVALS_MS, Settings};
use utilify_core::strip::{self, StripContent, StripRenderer};

/// The temperature and fan readout. Each shows when `Some`; `Some(None)`
/// is a value not read yet, drawn as `--`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Readout {
    pub celsius: Option<Option<f32>>,
    pub rpm: Option<Option<f32>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    OpenDashboard,
    /// The data workbench window.
    OpenWorkbench,
    /// "Other Time/Until…" and "Keep Awake Settings…": the dashboard's
    /// Awake tab.
    OpenAwakeTab,
    SetInterval(u64),
    ToggleRates,
    ToggleTemp,
    ToggleFanRpm,
    /// "Show Fans…": the dashboard's Fans tab.
    OpenFansTab,
    FanPreset(PresetChoice),
    OpenDownloads,
    StartAwake(Mode),
    EndAwake,
    ToggleAllowDisplaySleep,
    ToggleAllowClosedDisplaySleep,
    ToggleScreenSaver,
    ToggleAwakeOnLaunch,
    ToggleNotifyEnd,
    ToggleLaunchAtLogin,
    Quit,
}

/// A preset in the Fans menu. User presets go by their position in
/// [`FanSettings::presets`]; the menu is rebuilt when that list changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetChoice {
    Automatic,
    FullBlast,
    User(usize),
}

impl PresetChoice {
    /// The [`Active`] it selects, if the preset still exists.
    pub fn active(self, settings: &FanSettings) -> Option<Active> {
        Some(match self {
            PresetChoice::Automatic => Active::Automatic,
            PresetChoice::FullBlast => Active::FullBlast,
            PresetChoice::User(i) => Active::Preset(settings.presets.get(i)?.name.clone()),
        })
    }
}

impl MenuAction {
    pub fn id(self) -> String {
        match self {
            MenuAction::OpenDashboard => "dashboard".into(),
            MenuAction::OpenWorkbench => "workbench".into(),
            MenuAction::OpenAwakeTab => "awake:tab".into(),
            MenuAction::SetInterval(ms) => format!("interval:{ms}"),
            MenuAction::ToggleRates => "show_rates".into(),
            MenuAction::ToggleTemp => "show_temp".into(),
            MenuAction::ToggleFanRpm => "show_fan_rpm".into(),
            MenuAction::OpenFansTab => "fans:tab".into(),
            MenuAction::OpenDownloads => "downloads".into(),
            MenuAction::FanPreset(p) => match p {
                PresetChoice::Automatic => "fans:preset:auto".into(),
                PresetChoice::FullBlast => "fans:preset:full".into(),
                PresetChoice::User(i) => format!("fans:preset:user:{i}"),
            },
            MenuAction::StartAwake(mode) => format!(
                "awake:start:{}",
                match mode {
                    Mode::Indefinite => "indefinite".into(),
                    Mode::For(d) => format!("for:{}", d.as_secs()),
                    Mode::Until(m) => format!("until:{m}"),
                    Mode::WhileApp(pid) => format!("app:{pid}"),
                    Mode::WhileFileDownloading => "file".into(),
                    Mode::WhileNetworkBusy => "network".into(),
                }
            ),
            MenuAction::EndAwake => "awake:end".into(),
            MenuAction::ToggleAllowDisplaySleep => "awake:allow_display".into(),
            MenuAction::ToggleAllowClosedDisplaySleep => "awake:allow_closed".into(),
            MenuAction::ToggleScreenSaver => "awake:screen_saver".into(),
            MenuAction::ToggleAwakeOnLaunch => "awake:on_launch".into(),
            MenuAction::ToggleNotifyEnd => "awake:notify_end".into(),
            MenuAction::ToggleLaunchAtLogin => "login".into(),
            MenuAction::Quit => "quit".into(),
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Some(match id {
            "dashboard" => MenuAction::OpenDashboard,
            "workbench" => MenuAction::OpenWorkbench,
            "awake:tab" => MenuAction::OpenAwakeTab,
            "show_rates" => MenuAction::ToggleRates,
            "show_temp" => MenuAction::ToggleTemp,
            "show_fan_rpm" => MenuAction::ToggleFanRpm,
            "fans:tab" => MenuAction::OpenFansTab,
            "downloads" => MenuAction::OpenDownloads,
            "fans:preset:auto" => MenuAction::FanPreset(PresetChoice::Automatic),
            "fans:preset:full" => MenuAction::FanPreset(PresetChoice::FullBlast),
            "awake:end" => MenuAction::EndAwake,
            "awake:allow_display" => MenuAction::ToggleAllowDisplaySleep,
            "awake:allow_closed" => MenuAction::ToggleAllowClosedDisplaySleep,
            "awake:screen_saver" => MenuAction::ToggleScreenSaver,
            "awake:on_launch" => MenuAction::ToggleAwakeOnLaunch,
            "awake:notify_end" => MenuAction::ToggleNotifyEnd,
            "login" => MenuAction::ToggleLaunchAtLogin,
            "quit" => MenuAction::Quit,
            _ => {
                if let Some(i) = id.strip_prefix("fans:preset:user:") {
                    MenuAction::FanPreset(PresetChoice::User(i.parse().ok()?))
                } else if let Some(start) = id.strip_prefix("awake:start:") {
                    let (kind, arg) = start.split_once(':').unwrap_or((start, ""));
                    MenuAction::StartAwake(match kind {
                        "indefinite" => Mode::Indefinite,
                        "for" => Mode::For(Duration::from_secs(arg.parse().ok()?)),
                        "until" => Mode::Until(arg.parse().ok()?),
                        "app" => Mode::WhileApp(arg.parse().ok()?),
                        "file" => Mode::WhileFileDownloading,
                        "network" => Mode::WhileNetworkBusy,
                        _ => return None,
                    })
                } else {
                    MenuAction::SetInterval(id.strip_prefix("interval:")?.parse().ok()?)
                }
            }
        })
    }
}

/// How a fan is driven, for the Fans menu: `Auto`, `Constant 3000 rpm`,
/// `CPU Core Average 50–85°C`.
pub fn control_label(control: &Control, sensors: &[sensors::Sensor]) -> String {
    match control {
        Control::Constant(rpm) => format!("Constant {rpm:.0} rpm"),
        c => c.describe(|id| sensors::find(sensors, id).map(|s| s.name.clone())),
    }
}

/// `Left side: 2317 rpm · Auto`.
pub fn fan_line(fan: &FanStatus, sensors: &[sensors::Sensor]) -> String {
    format!(
        "{}: {:.0} rpm · {}",
        fan.name,
        fan.info.current,
        control_label(&fan.control, sensors)
    )
}

/// Why fan control isn't available, in a few words; `None` when it is.
pub fn helper_note(status: &HelperStatus) -> Option<&'static str> {
    match status {
        HelperStatus::Ready => None,
        HelperStatus::Unknown => Some("Checking the fan helper…"),
        HelperStatus::Unsupported => Some("Fan control needs Apple Silicon"),
        HelperStatus::NotInstalled => Some("Fan helper not installed"),
        HelperStatus::NotRunning => Some("Fan helper not running"),
        HelperStatus::PermissionDenied => Some("Fan control needs an admin user"),
        HelperStatus::Broken(_) => Some("Lost the fan helper"),
    }
}

/// The menu-bar readout the settings ask for, from the latest fan snapshot.
pub fn readout(settings: &Settings, fans: &FanSnapshot) -> Readout {
    let celsius = || {
        sensors::find(&fans.sensors, &settings.menu_temp_sensor)
            .map(|s| s.celsius)
            // Saved before a sensor rename, or not on this Mac.
            .or_else(|| sensors::cpu_average(&fans.sensors))
    };
    // A Mac without fans has nothing to show.
    let fanless = fans.read_at.is_some() && fans.fans.is_empty();
    Readout {
        celsius: settings.show_temp.then(celsius),
        rpm: (settings.show_fan_rpm && !fanless).then(|| fans.fastest_rpm()),
    }
}

/// Hover text for the status item: free space, the keep-awake session
/// when one runs, and the rates when the strip doesn't show them (`rates`).
/// With the rates in the strip the text only changes when the disk does,
/// so setting it costs nothing from one tick to the next.
pub fn tooltip(m: &Monitor, awake: Option<&str>, rates: bool) -> String {
    let mut lines = Vec::new();
    if rates {
        let r = m.rates();
        lines.push(format!(
            "↓ {}    ↑ {}",
            format::rate(r.down),
            format::rate(r.up)
        ));
    }
    lines.push(match m.disk() {
        Some(d) => format!(
            "Disk: {} free of {} ({} used)",
            format::bytes(d.available),
            format::bytes(d.total),
            format::percent(d.used_fraction())
        ),
        None => "Disk: unavailable".into(),
    });
    if let Some(a) = awake {
        lines.push(format!("Keeping awake: {a}"));
    }
    lines.join("\n")
}

/// The first line under "Keep Awake", like Amphetamine's session details.
pub fn session_line(k: &KeepAwake, now: Instant) -> String {
    let Some(s) = k.session() else {
        return "No Active Session".into();
    };
    match s.mode {
        Mode::Indefinite => "Indeterminate time remaining".into(),
        Mode::For(_) | Mode::Until(_) => {
            let left = s.remaining(now).unwrap_or_default();
            format!(
                "{} remaining",
                format::countdown(left.as_secs_f64().ceil() as u64)
            )
        }
        _ => s.status(now),
    }
}

pub fn screen_saver_label(settings: &Settings) -> String {
    format!(
        "Allow Screen Saver After {} of Inactivity",
        format::span_long(settings.awake_screen_saver_after().as_secs())
    )
}

/// The running-app list is a system query. It's refreshed when the pointer
/// reaches the status item, before the menu can open, and this often for a

/// What the strip shows for this model.
pub fn strip_content(m: &Model) -> StripContent {
    let r = m.monitor.rates();
    let readout = readout(&m.settings, &m.fans);
    // The fastest fan's limits, for its level bar.
    let rpm_range = m
        .fans
        .fans
        .iter()
        .max_by(|a, b| a.info.current.total_cmp(&b.info.current))
        .map(|f| (f.info.min, f.info.max));
    StripContent {
        points: m.monitor.history().tail(strip::SLOTS),
        rates: m.settings.show_rates.then_some((r.down, r.up)),
        disk_used: m.monitor.disk().map(|d| d.used_fraction()),
        awake: m.keep_awake.is_active(),
        celsius: readout.celsius,
        rpm: readout.rpm,
        rpm_range,
    }
}

const AWAKE_TITLE: &str = "Keep Awake";
const FANS_TITLE: &str = "Fans";

fn item(action: MenuAction, text: &str) -> TrayItem {
    TrayItem::action(action.id(), text)
}

fn keyed(item: TrayItem, chord: &str) -> TrayItem {
    match chord.parse() {
        Ok(shortcut) => item.key_equivalent(shortcut),
        Err(_) => item,
    }
}

fn check(action: MenuAction, text: &str, on: bool) -> TrayItem {
    TrayItem::check(action.id(), text, on)
}

/// A disabled line of text.
fn label(text: &str) -> TrayItem {
    TrayItem::action("", text).enabled(false)
}

/// The whole menu, from the model as it is now.
pub fn menu(m: &Model, apps: &[system::RunningApp], now: Instant) -> Vec<TrayItem> {
    let s = &m.settings;
    let refresh = TrayItem::submenu(
        "Refresh Every",
        INTERVALS_MS.iter().map(|&ms| {
            check(
                MenuAction::SetInterval(ms),
                &format::interval(ms),
                ms == s.interval_ms,
            )
        }),
    );
    vec![
        item(MenuAction::OpenDashboard, "Open Utilify"),
        // Off in builds without the workbench.
        keyed(item(MenuAction::OpenWorkbench, "Open Workbench"), "cmd+b")
            .enabled(utilify_core::workbench::is_available()),
        awake_menu(s, &m.keep_awake, apps, now),
        fans_menu(&m.fans, &m.fan_settings),
        keyed(
            item(
                MenuAction::OpenDownloads,
                &match m.downloads().active() {
                    0 => "Downloads…".to_string(),
                    n => format!("Downloads ({n} running)…"),
                },
            ),
            "cmd+d",
        ),
        TrayItem::Separator,
        refresh,
        check(
            MenuAction::ToggleRates,
            "Show Speeds in Menu Bar",
            s.show_rates,
        ),
        check(
            MenuAction::ToggleTemp,
            "Show Temperature in Menu Bar",
            s.show_temp,
        ),
        check(
            MenuAction::ToggleFanRpm,
            "Show Fan Speed in Menu Bar",
            s.show_fan_rpm,
        ),
        TrayItem::Separator,
        keyed(item(MenuAction::Quit, "Quit Utilify"), "cmd+q"),
    ]
}

/// Keep Awake, laid out like Amphetamine's menu: the current session and
/// its options, then the ways to start one, then quick settings.
fn awake_menu(s: &Settings, k: &KeepAwake, apps: &[system::RunningApp], now: Instant) -> TrayItem {
    let mut items = vec![label(&session_line(k, now))];
    // "Manual Activation" shows under the time only while a session runs.
    if let Some(session) = k.session() {
        items.push(label(session.activation.label()));
    }
    let timed = |list: &[u64], unit: u64| -> Vec<TrayItem> {
        list.iter()
            .map(|n| {
                let mode = Mode::For(Duration::from_secs(n * unit));
                item(MenuAction::StartAwake(mode), &mode.label())
            })
            .collect()
    };
    let mut app_items: Vec<TrayItem> = apps
        .iter()
        .map(|a| item(MenuAction::StartAwake(Mode::WhileApp(a.pid)), &a.name))
        .collect();
    if app_items.is_empty() {
        app_items.push(label("No Apps Running"));
    }
    let login = match system::login::enabled_cached() {
        Some(on) => check(
            MenuAction::ToggleLaunchAtLogin,
            "Launch Utilify at Login",
            on,
        ),
        None => check(
            MenuAction::ToggleLaunchAtLogin,
            "Launch Utilify at Login",
            false,
        )
        .enabled(false),
    };
    items.extend([
        TrayItem::Separator,
        check(
            MenuAction::ToggleAllowDisplaySleep,
            "Allow Display Sleep",
            s.awake_allow_display_sleep,
        ),
        check(
            MenuAction::ToggleAllowClosedDisplaySleep,
            "Allow System Sleep When Display Is Closed",
            s.awake_allow_closed_display_sleep,
        ),
        // The screen saver only needs starting while the display is kept on.
        check(
            MenuAction::ToggleScreenSaver,
            &screen_saver_label(s),
            s.awake_screen_saver,
        )
        .enabled(!s.awake_allow_display_sleep),
        keyed(item(MenuAction::EndAwake, "End Current Session"), "cmd+x").enabled(k.is_active()),
        TrayItem::Separator,
        label("Start New Session:"),
        keyed(
            item(MenuAction::StartAwake(Mode::Indefinite), "Indefinitely"),
            "cmd+i",
        ),
        TrayItem::submenu("Minutes", timed(&awake::MINUTES, 60)),
        TrayItem::submenu("Hours", timed(&awake::HOURS, 3600)),
        item(MenuAction::OpenAwakeTab, "Other Time/Until…"),
        TrayItem::submenu("While App Is Running", app_items),
        keyed(
            item(
                MenuAction::StartAwake(Mode::WhileFileDownloading),
                "While File Is Downloading",
            ),
            "cmd+f",
        ),
        item(
            MenuAction::StartAwake(Mode::WhileNetworkBusy),
            "While Network Is Busy",
        ),
        TrayItem::Separator,
        TrayItem::submenu(
            "Quick Settings",
            [
                check(
                    MenuAction::ToggleAwakeOnLaunch,
                    "Start Session When Utilify Launches",
                    s.awake_on_launch,
                ),
                check(
                    MenuAction::ToggleNotifyEnd,
                    "Notify When Session Ends",
                    s.awake_notify_end,
                ),
                login,
            ],
        ),
        keyed(
            item(MenuAction::OpenAwakeTab, "Keep Awake Settings…"),
            "cmd+,",
        ),
    ]);
    let title = match k.status(now) {
        Some(status) => format!("{AWAKE_TITLE}: {status}"),
        None => AWAKE_TITLE.to_string(),
    };
    TrayItem::submenu(title, items)
}

/// The Fans menu, laid out like Macs Fan Control's: each fan and how it's
/// driven, then the presets with a check on the active one, then Show Fans.
fn fans_menu(fans: &FanSnapshot, settings: &FanSettings) -> TrayItem {
    let note = if fans.overheat.is_some() {
        Some("Too hot: fans on automatic")
    } else if fans.foreign && fans.helper.is_ready() {
        Some("Another app is controlling the fans")
    } else {
        helper_note(&fans.helper)
    };
    let mut items: Vec<TrayItem> = fans
        .fans
        .iter()
        .map(|f| label(&fan_line(f, &fans.sensors)))
        .collect();
    if items.is_empty() {
        items.push(label("No Fans"));
    }
    items.push(TrayItem::Separator);
    let ready = fans.helper.is_ready();
    let mut choices = vec![
        (PresetChoice::Automatic, "Automatic".to_string()),
        (PresetChoice::FullBlast, "Full Blast".to_string()),
    ];
    choices.extend(
        settings
            .presets
            .iter()
            .enumerate()
            .map(|(i, p)| (PresetChoice::User(i), p.name.clone())),
    );
    for (choice, text) in choices {
        let on = choice.active(settings).as_ref() == Some(&settings.active);
        items.push(
            check(MenuAction::FanPreset(choice), &text, on)
                .enabled(ready || choice == PresetChoice::Automatic),
        );
    }
    items.push(TrayItem::Separator);
    if let Some(note) = note {
        items.push(label(note));
    }
    items.push(item(MenuAction::OpenFansTab, "Show Fans…"));
    let title = match settings.active {
        Active::Automatic => FANS_TITLE.to_string(),
        ref a => format!("{FANS_TITLE}: {}", a.label()),
    };
    TrayItem::submenu(title, items)
}

/// The strip at both scales, as the engine thread drew it.
#[derive(Default)]
pub struct Frame {
    /// One pixel per point, and two.
    pub at: [Canvas; 2],
    pub width_pt: u32,
}

/// The status item. Created on the main thread; [`StatusItem::update`] is
/// called from the engine thread.
pub struct StatusItem {
    tray: Tray,
    draw: Mutex<Draw>,
}

struct Draw {
    renderer: StripRenderer,
    frame: Arc<Frame>,
    tooltip: String,
    /// When the layers were last handed the picture, changed or not.
    pushed_at: Option<Instant>,
}

/// An unchanged strip is still pushed this often: a display plugged in or
/// a menu bar that turned light needs the picture again, and nothing tells
/// us when.
const REPUSH: Duration = Duration::from_secs(4);

impl StatusItem {
    /// Must run on the main thread. `on_event` runs there too.
    pub fn new(
        on_event: impl Fn(rune::TrayEvent) + Send + Sync + 'static,
    ) -> anyhow::Result<Arc<Self>> {
        let width = StripContent::default().width_pt();
        let spec = TraySpec::new(
            utilify_core::APP_IDENTIFIER,
            utilify_core::PRODUCT_NAME,
            blank(width),
        )
        .tooltip(utilify_core::PRODUCT_NAME)
        // Something to open on a right click; the real menu replaces it
        // as it opens.
        .menu(vec![item(MenuAction::Quit, "Quit Utilify")]);
        let tray = Tray::new(spec, on_event).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Arc::new(Self {
            tray,
            draw: Mutex::new(Draw {
                renderer: StripRenderer::new(),
                frame: Arc::new(Frame {
                    width_pt: width,
                    ..Default::default()
                }),
                tooltip: String::new(),
                pushed_at: None,
            }),
        }))
    }

    /// Hold the pressed look while the deck is open.
    pub fn set_highlighted(&self, on: bool) {
        self.tray.set_highlighted(on);
    }

    /// Replace the menu. Call from [`rune::TrayEvent::MenuOpened`].
    pub fn set_menu(&self, items: Vec<TrayItem>) {
        self.tray.set_menu(items);
    }

    /// Redraw from the model. Does nothing visible when nothing changed.
    pub fn update(&self, m: &Model) {
        let content = strip_content(m);
        let now = Instant::now();
        let mut d = self.draw.lock().unwrap_or_else(|e| e.into_inner());
        let d = &mut *d;

        let mut frame = Frame {
            at: d.frame.at.clone(),
            width_pt: content.width_pt(),
        };
        let mut changed = false;
        for (i, canvas) in frame.at.iter_mut().enumerate() {
            changed |= d.renderer.render(&content, i as u32 + 1, canvas);
        }
        if changed {
            if frame.width_pt != d.frame.width_pt
                && let Err(e) = self.tray.set_icon(blank(frame.width_pt))
            {
                log::warn!("Resizing the status item failed: {e}");
            }
            d.frame = Arc::new(frame);
        }
        if changed || d.pushed_at.is_none_or(|t| now.duration_since(t) >= REPUSH) {
            d.pushed_at = Some(now);
            layers::push(d.frame.clone());
        }

        // A countdown would change the text every second; the menu has it.
        let status = m.keep_awake.session().map(|s| s.mode.label());
        let tip = tooltip(&m.monitor, status.as_deref(), !m.settings.show_rates);
        if tip != d.tooltip {
            self.tray.set_tooltip(&tip);
            d.tooltip = tip;
        }
    }
}

/// The status item on the display the pointer is on, and that display's
/// width, in points from its top-left. Main thread only.
///
/// Not `Tray::rect`: that reports the item's first window, which on a
/// display with a notch may be a copy macOS has hidden for want of room.
pub fn item_under_pointer() -> (Option<crate::placement::Item>, f64) {
    layers::item_under_pointer()
}

/// A see-through image that gives the item its width.
fn blank(width_pt: u32) -> TrayIcon {
    let (w, h) = (width_pt * 2, strip::HEIGHT_PT * 2);
    TrayIcon::rgba(w, h, vec![0; (w * h * 4) as usize])
        .point_size(width_pt as f32, strip::HEIGHT_PT as f32)
        .template(true)
}

/// The strip as Core Animation layers.
///
/// macOS shows a status item once per display, each in an `NSStatusBarWindow`
/// of this app, and keeps a few spare copies besides. Every one of those
/// windows gets a layer of its own, with the picture in that window's scale
/// and ink: white on a dark menu bar, black on a light one.
#[cfg(target_os = "macos")]
mod layers {
    use super::Frame;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{class, msg_send};
    use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::sync::Arc;
    use utilify_core::strip::HEIGHT_PT;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGDataProviderCreateWithCFData(data: *const c_void) -> *mut c_void;
        fn CGImageCreate(
            w: usize,
            h: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            info: u32,
            provider: *mut c_void,
            decode: *const f64,
            interpolate: bool,
            intent: i32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
        fn CGDataProviderRelease(provider: *mut c_void);
        fn CGColorSpaceRelease(space: *mut c_void);
    }

    const LAYER_NAME: &str = "utilify-strip";
    /// The ink's opacity, as template images get in the menu bar (measured
    /// from a screen capture: white at about 94%).
    const INK_ALPHA: u8 = 240;
    /// How much macOS dims status items on a display that isn't the active
    /// one (measured the same way: about 37% against 94%).
    const INACTIVE_OPACITY: f32 = 0.39;

    /// Show `frame`, from any thread.
    pub fn push(frame: Arc<Frame>) {
        dispatch2::DispatchQueue::main().exec_async(move || {
            // SAFETY: on the main thread, where AppKit and its layers live.
            unsafe { apply(&frame) }
        });
    }

    /// See [`super::item_under_pointer`].
    pub fn item_under_pointer() -> (Option<crate::placement::Item>, f64) {
        // SAFETY: called on the main thread; plain AppKit getters.
        unsafe {
            let pointer: NSPoint = msg_send![class!(NSEvent), mouseLocation];
            let inside = |r: NSRect| {
                pointer.x >= r.origin.x
                    && pointer.x < r.origin.x + r.size.width
                    && pointer.y >= r.origin.y
                    && pointer.y < r.origin.y + r.size.height
            };
            let screens: Retained<NSArray<AnyObject>> = msg_send![class!(NSScreen), screens];
            let Some((screen, visible)) = screens
                .iter()
                .map(|s| -> (NSRect, NSRect) {
                    (msg_send![&*s, frame], msg_send![&*s, visibleFrame])
                })
                .find(|(f, _)| inside(*f))
            else {
                return (None, 1440.0);
            };
            let top = screen.origin.y + screen.size.height;
            // The menu bar's height. The item's window hangs a little below
            // the bar, so its own bottom edge isn't the one to hang from.
            let bar = top - (visible.origin.y + visible.size.height);
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let windows: Retained<NSArray<AnyObject>> = msg_send![app, windows];
            let item = windows.iter().find_map(|window| {
                let window = &*window as *const AnyObject as *mut AnyObject;
                if !class_name_has(window, "NSStatusBarWindow") {
                    return None;
                }
                let f: NSRect = msg_send![window, frame];
                log::trace!("Status window {f:?}; display {screen:?}");
                let mid = NSPoint::new(f.origin.x + f.size.width / 2.0, f.origin.y);
                // In this display's menu bar, not parked out of sight.
                let on_screen = mid.x >= screen.origin.x
                    && mid.x < screen.origin.x + screen.size.width
                    && top - (f.origin.y + f.size.height) < 8.0
                    && top - f.origin.y > 0.0;
                on_screen.then(|| crate::placement::Item {
                    x: f.origin.x - screen.origin.x,
                    w: f.size.width,
                    bottom: if bar > 0.0 { bar } else { top - f.origin.y },
                })
            });
            (item, screen.size.width)
        }
    }

    /// An image of the strip for one scale and ink, made once per frame
    /// however many windows share it.
    struct Images<'a> {
        frame: &'a Frame,
        made: [[*mut c_void; 2]; 2],
        rgba: Vec<u8>,
    }

    impl Images<'_> {
        unsafe fn get(&mut self, two_x: bool, dark: bool) -> *mut c_void {
            let slot = &mut self.made[two_x as usize][dark as usize];
            if slot.is_null() {
                let canvas = &self.frame.at[two_x as usize];
                if canvas.width == 0 || canvas.height == 0 {
                    return std::ptr::null_mut();
                }
                let ink = if dark { [255; 3] } else { [0; 3] };
                canvas.to_rgba(ink, INK_ALPHA, true, &mut self.rgba);
                unsafe {
                    let data: Retained<AnyObject> = msg_send![
                        class!(NSData),
                        dataWithBytes: self.rgba.as_ptr() as *const c_void,
                        length: self.rgba.len()
                    ];
                    let provider =
                        CGDataProviderCreateWithCFData(&*data as *const AnyObject as *const c_void);
                    let space = CGColorSpaceCreateDeviceRGB();
                    // 1: premultiplied alpha last.
                    *slot = CGImageCreate(
                        canvas.width as usize,
                        canvas.height as usize,
                        8,
                        32,
                        canvas.width as usize * 4,
                        space,
                        1,
                        provider,
                        std::ptr::null(),
                        false,
                        0,
                    );
                    CGDataProviderRelease(provider);
                    CGColorSpaceRelease(space);
                }
            }
            *slot
        }
    }

    impl Drop for Images<'_> {
        fn drop(&mut self) {
            for image in self.made.iter().flatten() {
                if !image.is_null() {
                    // SAFETY: made by CGImageCreate above; the layers hold
                    // their own references.
                    unsafe { CGImageRelease(*image) };
                }
            }
        }
    }

    unsafe fn class_name_has(object: *mut AnyObject, part: &str) -> bool {
        unsafe {
            let cls: &AnyClass = msg_send![object, class];
            cls.name().to_str().unwrap_or("").contains(part)
        }
    }

    /// The status-bar button under `view`, if it has one.
    unsafe fn find_button(view: *mut AnyObject, depth: u32) -> Option<*mut AnyObject> {
        unsafe {
            if view.is_null() || depth > 6 {
                return None;
            }
            if class_name_has(view, "NSStatusBarButton") {
                return Some(view);
            }
            let subviews: Retained<NSArray<AnyObject>> = msg_send![view, subviews];
            subviews
                .iter()
                .find_map(|s| find_button(&*s as *const AnyObject as *mut AnyObject, depth + 1))
        }
    }

    /// What's known about one status-bar window from the last push, so a
    /// tick only swaps the picture.
    #[derive(Clone, Copy)]
    struct Placed {
        host: *mut AnyObject,
        layer: *mut AnyObject,
        /// What the layer's frame was worked out for.
        width_pt: u32,
        bounds: (f64, f64),
        opacity: f32,
    }

    thread_local! {
        /// By window. Main thread only.
        static PLACED: RefCell<HashMap<usize, Placed>> = RefCell::new(HashMap::new());
    }

    /// A new strip layer on `host`.
    unsafe fn add_layer(host: *mut AnyObject) -> *mut AnyObject {
        unsafe {
            let layer: *mut AnyObject = msg_send![class!(CALayer), layer];
            let _: () = msg_send![layer, setName: &*NSString::from_str(LAYER_NAME)];
            // Whole pixels, doubled or not: never smoothed.
            let nearest = NSString::from_str("nearest");
            let _: () = msg_send![layer, setMagnificationFilter: &*nearest];
            let _: () = msg_send![layer, setMinificationFilter: &*nearest];
            let _: () = msg_send![host, addSublayer: layer];
            layer
        }
    }

    /// Where the strip goes in `content`: over the button where there is
    /// one, else in the middle.
    unsafe fn strip_rect(content: *mut AnyObject, bounds: NSRect, width_pt: u32) -> NSRect {
        unsafe {
            let (w, h) = (width_pt as f64, HEIGHT_PT as f64);
            let mut origin = NSPoint::new(
                ((bounds.size.width - w) / 2.0).round(),
                ((bounds.size.height - h) / 2.0).round(),
            );
            if let Some(button) = find_button(content, 0) {
                let b: NSRect = msg_send![button, bounds];
                let nil: *mut AnyObject = std::ptr::null_mut();
                let in_window: NSRect = msg_send![button, convertRect: b, toView: nil];
                let in_content: NSRect = msg_send![content, convertRect: in_window, fromView: nil];
                origin = NSPoint::new(
                    (in_content.origin.x + (in_content.size.width - w) / 2.0).round(),
                    (in_content.origin.y + (in_content.size.height - h) / 2.0).round(),
                );
            }
            NSRect::new(origin, NSSize::new(w, h))
        }
    }

    unsafe fn apply(frame: &Frame) {
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let windows: Retained<NSArray<AnyObject>> = msg_send![app, windows];
            let active_screen: *mut AnyObject = msg_send![class!(NSScreen), mainScreen];
            let mut images = Images {
                frame,
                made: [[std::ptr::null_mut(); 2]; 2],
                rgba: Vec::new(),
            };
            let mut placed = PLACED.with(|p| std::mem::take(&mut *p.borrow_mut()));
            let mut seen = HashMap::with_capacity(placed.len());
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: true];
            for window in windows.iter() {
                let window = &*window as *const AnyObject as *mut AnyObject;
                if !class_name_has(window, "NSStatusBarWindow") {
                    continue;
                }
                // Only the copy on the active display says which screen it's
                // on. The copies macOS keeps for the other displays report
                // none, and they need the picture just the same.
                let screen: *mut AnyObject = msg_send![window, screen];
                let content: *mut AnyObject = msg_send![window, contentView];
                if content.is_null() {
                    continue;
                }
                let host: *mut AnyObject = msg_send![content, layer];
                if host.is_null() {
                    continue;
                }
                let bounds: NSRect = msg_send![host, bounds];
                let size = (bounds.size.width, bounds.size.height);
                // The layer from last time, if the view still has it.
                let mut p = match placed.remove(&(window as usize)) {
                    Some(p)
                        if p.host == host && {
                            let parent: *mut AnyObject = msg_send![p.layer, superlayer];
                            parent == host
                        } =>
                    {
                        p
                    }
                    _ => Placed {
                        host,
                        layer: add_layer(host),
                        width_pt: 0,
                        bounds: (0.0, 0.0),
                        opacity: -1.0,
                    },
                };
                if p.width_pt != frame.width_pt || p.bounds != size {
                    let rect = strip_rect(content, bounds, frame.width_pt);
                    let _: () = msg_send![p.layer, setFrame: rect];
                    p.width_pt = frame.width_pt;
                    p.bounds = size;
                }

                let appearance: Retained<AnyObject> = msg_send![window, effectiveAppearance];
                let name: Retained<NSString> = msg_send![&*appearance, name];
                let dark = name.to_string().contains("Dark");
                let scale: f64 = msg_send![window, backingScaleFactor];
                let image = images.get(scale > 1.5, dark);
                let _: () = msg_send![p.layer, setContents: image as *mut AnyObject];
                let opacity: f32 = if screen == active_screen {
                    1.0
                } else {
                    INACTIVE_OPACITY
                };
                if p.opacity != opacity {
                    let _: () = msg_send![p.layer, setOpacity: opacity];
                    p.opacity = opacity;
                }
                seen.insert(window as usize, p);
            }
            let _: () = msg_send![class!(CATransaction), commit];
            // Layers of windows that are gone went with them.
            PLACED.with(|p| *p.borrow_mut() = seen);
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod layers {
    pub fn push(_frame: std::sync::Arc<super::Frame>) {}

    pub fn item_under_pointer() -> (Option<crate::placement::Item>, f64) {
        (None, 1440.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_core::awake::{Activation, Session};
    use utilify_core::disk::DiskUsage;
    use utilify_core::net::InterfaceCounters;

    #[test]
    fn the_menu_builders_give_every_item_a_known_id() {
        fn walk(items: &[TrayItem], out: &mut Vec<String>) {
            for i in items {
                match i {
                    TrayItem::Action {
                        id, enabled: true, ..
                    }
                    | TrayItem::Check {
                        id, enabled: true, ..
                    } => out.push(id.clone()),
                    TrayItem::Submenu { items, .. } => walk(items, out),
                    _ => {}
                }
            }
        }
        let fans = fans_menu(&FanSnapshot::default(), &FanSettings::default());
        let awake = awake_menu(
            &Settings::default(),
            &KeepAwake::default(),
            &[],
            Instant::now(),
        );
        let mut ids = Vec::new();
        walk(&[fans, awake], &mut ids);
        assert!(!ids.is_empty());
        for id in ids {
            assert!(MenuAction::parse(&id).is_some(), "{id}");
        }
    }

    #[test]
    fn menu_ids_round_trip() {
        for a in [
            MenuAction::OpenDashboard,
            MenuAction::OpenWorkbench,
            MenuAction::OpenAwakeTab,
            MenuAction::SetInterval(500),
            MenuAction::SetInterval(5000),
            MenuAction::ToggleRates,
            MenuAction::ToggleTemp,
            MenuAction::ToggleFanRpm,
            MenuAction::OpenFansTab,
            MenuAction::OpenDownloads,
            MenuAction::FanPreset(PresetChoice::Automatic),
            MenuAction::FanPreset(PresetChoice::FullBlast),
            MenuAction::FanPreset(PresetChoice::User(3)),
            MenuAction::StartAwake(Mode::Indefinite),
            MenuAction::StartAwake(Mode::For(Duration::from_secs(900))),
            MenuAction::StartAwake(Mode::Until(18 * 60 + 30)),
            MenuAction::StartAwake(Mode::WhileApp(4242)),
            MenuAction::StartAwake(Mode::WhileFileDownloading),
            MenuAction::StartAwake(Mode::WhileNetworkBusy),
            MenuAction::EndAwake,
            MenuAction::ToggleAllowDisplaySleep,
            MenuAction::ToggleAllowClosedDisplaySleep,
            MenuAction::ToggleScreenSaver,
            MenuAction::ToggleAwakeOnLaunch,
            MenuAction::ToggleNotifyEnd,
            MenuAction::ToggleLaunchAtLogin,
            MenuAction::Quit,
        ] {
            assert_eq!(MenuAction::parse(&a.id()), Some(a));
        }
        assert_eq!(MenuAction::parse("interval:abc"), None);
        assert_eq!(MenuAction::parse("bogus"), None);
        assert_eq!(MenuAction::parse("awake:start:for:soon"), None);
        assert_eq!(MenuAction::parse("awake:start:nap"), None);
        assert_eq!(MenuAction::parse("fans:preset:user:x"), None);
    }

    #[test]
    fn session_lines_read_like_amphetamine() {
        let t0 = Instant::now();
        let mut k = KeepAwake::default();
        assert_eq!(session_line(&k, t0), "No Active Session");
        let start = |mode| Session::new(mode, Activation::Manual, None, t0, 0);
        k.start(start(Mode::Indefinite));
        assert_eq!(session_line(&k, t0), "Indeterminate time remaining");
        k.start(start(Mode::For(Duration::from_secs(300))));
        assert_eq!(session_line(&k, t0), "5:00 remaining");
        assert_eq!(
            session_line(&k, t0 + Duration::from_millis(1500)),
            "4:59 remaining"
        );
        k.start(start(Mode::WhileFileDownloading));
        assert_eq!(session_line(&k, t0), "While a file downloads");
        assert_eq!(
            screen_saver_label(&Settings::default()),
            "Allow Screen Saver After 45 min of Inactivity"
        );
    }

    #[test]
    fn tooltip_shows_rates_and_disk() {
        let iface = |rx| InterfaceCounters {
            name: "en0".into(),
            up: true,
            running: true,
            loopback: false,
            rx_bytes: rx,
            tx_bytes: 0,
            baudrate: 1_000_000_000,
        };
        let mut m = Monitor::new(10);
        let t0 = Instant::now();
        let disk = || {
            Some(DiskUsage {
                total: 500_000_000_000,
                available: 200_000_000_000,
            })
        };
        m.tick_with(t0, &[iface(0)], disk);
        m.tick_with(t0 + Duration::from_secs(1), &[iface(12_500_000)], disk);
        assert_eq!(
            tooltip(&m, None, true),
            "↓ 12.5 MB/s    ↑ 0 B/s\nDisk: 200 GB free of 500 GB (60% used)"
        );
        assert_eq!(
            tooltip(&m, None, false),
            "Disk: 200 GB free of 500 GB (60% used)"
        );
        assert_eq!(
            tooltip(&Monitor::new(10), Some("30 minutes"), true),
            "↓ 0 B/s    ↑ 0 B/s\nDisk: unavailable\nKeeping awake: 30 minutes"
        );
    }

    fn fan(index: u8, current: f32, control: Control) -> FanStatus {
        FanStatus {
            info: utilify_smc::FanInfo {
                index,
                current,
                min: 1000.0,
                max: 5000.0,
                target: current,
                manual: false,
            },
            name: utilify_core::fans::fan_name(index, 2),
            control,
            target: None,
            issue: None,
        }
    }

    fn cpu(c: f32) -> sensors::Sensor {
        sensors::Sensor {
            id: sensors::CPU_AVERAGE_ID.into(),
            name: "CPU Core Average".into(),
            group: sensors::SensorGroup::Cpu,
            celsius: c,
        }
    }

    #[test]
    fn fan_lines_read_like_macs_fan_control() {
        let s = [cpu(50.0)];
        assert_eq!(
            fan_line(&fan(0, 2316.6, Control::Auto), &s),
            "Left side: 2317 rpm · Auto"
        );
        assert_eq!(
            fan_line(&fan(1, 3000.0, Control::Constant(3000.0)), &s),
            "Right side: 3000 rpm · Constant 3000 rpm"
        );
        let curve = Control::SensorCurve {
            sensor_id: sensors::CPU_AVERAGE_ID.into(),
            from_c: 50.0,
            to_c: 85.0,
        };
        assert_eq!(
            fan_line(&fan(1, 2000.0, curve), &s),
            "Right side: 2000 rpm · CPU Core Average 50–85°C"
        );
        assert_eq!(helper_note(&HelperStatus::Ready), None);
        assert_eq!(
            helper_note(&HelperStatus::NotInstalled),
            Some("Fan helper not installed")
        );
    }

    #[test]
    fn preset_choices_map_to_active() {
        let mut settings = FanSettings::default();
        assert_eq!(
            PresetChoice::FullBlast.active(&settings),
            Some(Active::FullBlast)
        );
        assert_eq!(PresetChoice::User(0).active(&settings), None);
        settings.presets.push(utilify_core::fans::Preset {
            name: "Quiet".into(),
            controls: vec![],
        });
        assert_eq!(
            PresetChoice::User(0).active(&settings),
            Some(Active::Preset("Quiet".into()))
        );
    }

    #[test]
    fn readout_follows_the_settings() {
        let fans = FanSnapshot {
            fans: vec![fan(0, 2000.0, Control::Auto), fan(1, 2500.0, Control::Auto)],
            sensors: vec![cpu(61.0)],
            read_at: Some(Instant::now()),
            ..Default::default()
        };
        let mut settings = Settings::default();
        assert_eq!(readout(&settings, &fans), Readout::default());
        settings.show_temp = true;
        settings.show_fan_rpm = true;
        assert_eq!(
            readout(&settings, &fans),
            Readout {
                celsius: Some(Some(61.0)),
                rpm: Some(Some(2500.0)),
            }
        );
        // An unknown sensor falls back to the CPU average; before the first
        // reading there's nothing yet.
        settings.menu_temp_sensor = "gone".into();
        assert_eq!(readout(&settings, &fans).celsius, Some(Some(61.0)));
        assert_eq!(
            readout(&settings, &FanSnapshot::default()),
            Readout {
                celsius: Some(None),
                rpm: Some(None),
            }
        );
        // Fanless: no rpm line at all.
        let fanless = FanSnapshot {
            read_at: Some(Instant::now()),
            ..Default::default()
        };
        assert_eq!(readout(&settings, &fanless).rpm, None);
    }
}
