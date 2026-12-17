//! Utilify: menu-bar utilities for macOS. A network and storage monitor
//! with keep awake and fan control (on top of `utilify-core`), drawn with
//! Rune. The data workbench is a separate, optional program
//! (`utilify_core::workbench` starts it).
//!
//! Three threads matter:
//!
//! - the [`engine`] owns the model and samples on a timer;
//! - the main thread runs Rune: the status item's events and, while it's
//!   open, the [`deck`];
//! - the fan thread (`utilify_core::fans::service`) reads fans and sensors.
//!
//! With the deck closed the main thread sleeps: the engine redraws the
//! status item by swapping a layer's contents ([`status`]) and nothing else
//! runs.

pub mod control;
pub mod deck;
pub mod engine;
pub mod notify;
pub mod placement;
pub mod status;
pub mod system;

use crate::deck::{Deck, Panel};
use crate::engine::{Engine, Model, Problem};
use crate::status::{MenuAction, StatusItem};
use rune::{AppHandle, TrayEvent, WindowOptions};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use utilify_core::awake::{Activation, Mode};

/// What the rest of the app reaches the UI through, from any thread.
pub struct Shell {
    pub engine: Engine,
    handle: AppHandle<Deck>,
    status: Arc<StatusItem>,
    /// When the deck last closed: the click that closes it (by taking
    /// focus away) mustn't open it again.
    closed_at: Mutex<Option<Instant>>,
    /// The apps offered under "While App Is Running" when the menu last
    /// opened, for their names.
    apps: Mutex<Vec<system::RunningApp>>,
    /// A dialog of ours has the focus, so losing it doesn't put the deck
    /// away.
    held: AtomicBool,
}

static SHELL: OnceLock<Shell> = OnceLock::new();

/// A click on the status item this soon after the deck closed is the click
/// that closed it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// The running app's shell. `None` in tests and headless runs.
pub fn shell() -> Option<&'static Shell> {
    SHELL.get()
}

impl Shell {
    pub fn is_open(&self) -> bool {
        self.engine.watching()
    }

    /// Open the deck under the status item, on `panel` if given.
    pub fn open(&'static self, panel: Option<Panel>) {
        // The snapshot it draws from, before it shows.
        self.engine.set_watching(true);
        self.handle.update(move |deck, _| {
            // On the UI thread: the displays can be read here.
            if let Some(panel) = panel {
                deck.show(panel);
            }
            deck.opened();
            self.place();
            self.status.set_highlighted(true);
            self.handle.open();
        });
    }

    pub fn close(&self) {
        if !self.engine.watching() {
            return;
        }
        *self.closed_at.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.engine.set_watching(false);
        self.status.set_highlighted(false);
        self.handle.hide();
    }

    /// A click on the status item.
    pub fn toggle(&'static self) {
        if self.is_open() {
            return self.close();
        }
        let just_closed = self
            .closed_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some_and(|t| t.elapsed() < REOPEN_GUARD);
        if !just_closed {
            self.open(None);
        }
    }

    /// Quit through the normal path (fans back to automatic and all).
    pub fn quit(&self) {
        self.handle.quit();
    }

    /// Put `text` on the clipboard.
    pub fn copy(&self, text: String) {
        self.handle.update(move |_, tx| tx.copy(text));
    }

    /// Move the deck under the status item on the pointer's display. UI
    /// thread only.
    fn place(&self) {
        let (item, screen_w) = status::item_under_pointer();
        let (x, y) = placement::place(item, screen_w, deck::SIZE.0 as f64);
        log::debug!("Status item {item:?} on a display {screen_w} wide: deck at {x}, {y}");
        self.handle.place(
            rune::DisplayTarget::UnderPointer,
            rune::OverlayPlacement::Rect {
                x: x as f32,
                y: y as f32,
                width: deck::SIZE.0,
                height: deck::SIZE.1,
            },
        );
    }

    fn on_tray(&'static self, event: TrayEvent) {
        match event {
            TrayEvent::Activate { .. } => self.toggle(),
            TrayEvent::MenuOpened => {
                // Built now, from the model as it is, and only now: a tick
                // never touches the menu.
                system::login::refresh();
                let apps = system::running_apps();
                *self.apps.lock().unwrap_or_else(|e| e.into_inner()) = apps.clone();
                let menu = self.engine.ask(Duration::from_millis(250), move |m| {
                    status::menu(m, &apps, Instant::now())
                });
                if let Some(menu) = menu {
                    self.status.set_menu(menu);
                }
            }
            TrayEvent::Menu(id) => {
                if let Some(action) = MenuAction::parse(&id) {
                    self.on_menu(action);
                }
            }
            _ => {}
        }
    }

    fn on_menu(&'static self, action: MenuAction) {
        let set = |f: fn(&mut utilify_core::settings::Settings)| {
            self.engine.run(move |m| m.update_settings(f));
        };
        match action {
            MenuAction::OpenDashboard => self.open(None),
            MenuAction::OpenWorkbench => open_workbench(),
            MenuAction::Quit => self.quit(),
            MenuAction::SetInterval(ms) => self
                .engine
                .run(move |m| m.update_settings(|s| s.interval_ms = ms)),
            MenuAction::ToggleRates => set(|s| s.show_rates = !s.show_rates),
            MenuAction::ToggleTemp => set(|s| s.show_temp = !s.show_temp),
            MenuAction::ToggleFanRpm => set(|s| s.show_fan_rpm = !s.show_fan_rpm),
            MenuAction::OpenFansTab => self.open(Some(Panel::Fans)),
            MenuAction::FanPreset(choice) => self.engine.run(move |m| {
                if let Some(active) = choice.active(&m.fan_settings) {
                    m.update_fan_settings(|s, _| s.active = active);
                }
            }),
            MenuAction::OpenDownloads => self.open(Some(Panel::Downloads)),
            MenuAction::OpenAwakeTab => self.open(Some(Panel::Awake)),
            MenuAction::StartAwake(mode) => {
                let subject = match mode {
                    Mode::WhileApp(pid) => self
                        .apps
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .iter()
                        .find(|a| a.pid == pid)
                        .map(|a| a.name.clone()),
                    _ => None,
                };
                self.engine
                    .run(move |m| m.start_keep_awake(mode, Activation::Manual, subject));
            }
            MenuAction::EndAwake => self.engine.run(|m| m.stop_keep_awake()),
            MenuAction::ToggleAllowDisplaySleep => {
                set(|s| s.awake_allow_display_sleep = !s.awake_allow_display_sleep)
            }
            MenuAction::ToggleAllowClosedDisplaySleep => {
                set(|s| s.awake_allow_closed_display_sleep = !s.awake_allow_closed_display_sleep)
            }
            MenuAction::ToggleScreenSaver => set(|s| s.awake_screen_saver = !s.awake_screen_saver),
            MenuAction::ToggleAwakeOnLaunch => set(|s| s.awake_on_launch = !s.awake_on_launch),
            MenuAction::ToggleNotifyEnd => set(|s| s.awake_notify_end = !s.awake_notify_end),
            MenuAction::ToggleLaunchAtLogin => self.engine.run(toggle_launch_at_login),
        }
    }
}

pub fn run() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    // Rune's headless tools (--snap, --tree) draw the deck alone: no status
    // item, no engine, no sockets.
    if rune::is_headless() {
        return deck::app(None).run();
    }
    log::info!(
        "Starting {} v{}",
        utilify_core::PRODUCT_NAME,
        env!("CARGO_PKG_VERSION")
    );
    let settings_path = utilify_core::settings::default_path();
    // Held until the CLI socket is up, so `utilifyctl settings set` with
    // the app closed can't write after this load and go unseen.
    let startup_lock =
        settings_path
            .as_deref()
            .and_then(|p| match utilify_core::settings::lock(p) {
                Ok(l) => Some(l),
                Err(e) => {
                    log::warn!("Couldn't lock the settings: {e}");
                    None
                }
            });
    let settings = settings_path
        .as_deref()
        .map(utilify_core::settings::load)
        .unwrap_or_default();
    let awake_on_launch = settings.awake_on_launch;

    // The engine starts first and draws the status item as soon as there is
    // one; until then its hook has nowhere to draw.
    let engine = Engine::start(settings, settings_path, |model, watching| {
        let Some(shell) = shell() else { return };
        shell.status.update(model);
        if watching {
            let snapshot = Arc::new(model.snapshot());
            shell
                .handle
                .update_if(move |deck, _| deck.set_snapshot(snapshot));
        }
    });

    let app = deck::app(Some(engine.clone()))
        // Menu-bar only: no Dock icon or app menu, even when run unbundled
        // (the bundle also sets LSUIElement).
        .accessory()
        .windowless()
        // Closed, the deck holds no GPU device or renderer.
        .release_gpu_when_closed()
        // A panel that takes keys without activating the app. Not
        // `launcher_panel`: that draws a first frame at launch to open
        // faster, and an app that mostly sits closed shouldn't pay for a
        // GPU device it may never show.
        .window_options(
            WindowOptions::default()
                .visible(false)
                .borderless(true)
                .transparent(true)
                .resizable(false)
                .min_size((0.0, 0.0))
                .macos(|m| {
                    m.nonactivating_panel(true)
                        .corner_radius(deck::CORNER)
                        .shadow(true)
                }),
        )
        .on_focus(|_, focused, _| {
            // Clicking anywhere else puts the deck away.
            if !focused
                && !pinned()
                && let Some(shell) = shell()
                && !shell.held.load(Ordering::Relaxed)
            {
                shell.close();
            }
        })
        .on_quit(|_, _| {
            control::stop();
            if let Some(shell) = shell() {
                shell.engine.shutdown(Duration::from_secs(4));
            }
            // Warnings about the fans or the session no longer apply.
            for tag in Model::alert_tags() {
                notify::retract(tag);
            }
        });

    let status = match StatusItem::new(|event| {
        if let Some(shell) = shell() {
            shell.on_tray(event);
        }
    }) {
        Ok(s) => s,
        Err(e) => {
            log::error!("Failed to create the status item: {e}");
            engine.shutdown(Duration::from_secs(2));
            return;
        }
    };
    let _ = SHELL.set(Shell {
        engine: engine.clone(),
        handle: app.handle(),
        status,
        closed_at: Mutex::new(None),
        apps: Mutex::new(Vec::new()),
        held: AtomicBool::new(false),
    });
    let shell = shell().expect("just set");

    notify::on_click(handle_notification);
    control::start(shell);
    drop(startup_lock);
    if awake_on_launch {
        engine.run(|m| m.start_keep_awake(Mode::Indefinite, Activation::AtLaunch, None));
    }
    // Draw the status item now rather than at the next tick.
    engine.run(|_| {});
    dev_hooks(shell);
    app.run();
}

/// Keep the deck open while a dialog of ours has the focus.
pub fn hold_open(on: bool) {
    if let Some(shell) = shell() {
        shell.held.store(on, Ordering::Relaxed);
    }
}

/// Debug builds: UTILIFY_DEV_OPEN_DECK opens the deck at launch, for
/// checking it without clicking the status item; UTILIFY_DEV_PANEL picks
/// the panel (overview, network, storage, awake, fans, downloads, settings);
/// UTILIFY_DEV_SPEED_TEST starts a speed test; UTILIFY_DEV_AWAKE a
/// 30-minute keep-awake session; UTILIFY_DEV_PIN keeps the deck open when
/// focus moves away. UTILIFY_DEV_QUIT_AFTER=<secs> quits through the normal
/// path (fans back to automatic and all), for scripted checks; that one
/// works in release builds too, for measuring them.
fn dev_hooks(shell: &'static Shell) {
    if let Some(secs) = std::env::var("UTILIFY_DEV_QUIT_AFTER")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        let _ = std::thread::Builder::new()
            .name("quit-after".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_secs(secs));
                shell.quit();
            });
    }
    if !cfg!(debug_assertions) {
        return;
    }
    if std::env::var_os("UTILIFY_DEV_OPEN_WORKBENCH").is_some() {
        open_workbench();
    }
    if std::env::var_os("UTILIFY_DEV_SPEED_TEST").is_some() {
        shell.engine.run(|m| m.start_speed_test());
    }
    if std::env::var_os("UTILIFY_DEV_AWAKE").is_some() {
        shell.engine.run(|m| {
            m.start_keep_awake(
                Mode::For(Duration::from_secs(30 * 60)),
                Activation::Manual,
                None,
            )
        });
    }
    if std::env::var_os("UTILIFY_DEV_OPEN_DECK").is_some() {
        let panel = std::env::var("UTILIFY_DEV_PANEL")
            .ok()
            .and_then(|p| Panel::parse(&p));
        // Once the status item has a place in the menu bar to hang from.
        let _ = std::thread::Builder::new()
            .name("dev-open".into())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                shell.open(panel);
            });
    }
}

fn pinned() -> bool {
    cfg!(debug_assertions) && std::env::var_os("UTILIFY_DEV_PIN").is_some()
}

/// A click on one of our notifications, or one of its buttons: do what the
/// button says, or show the panel it's about.
fn handle_notification(tag: &str, action: Option<&str>) {
    use utilify_core::alerts::{self as a, AlertKind};
    let Some(shell) = shell() else { return };
    let kind = AlertKind::from_tag(tag);
    log::info!("Notification {tag} answered with {action:?}");
    match action {
        Some(a::ACTION_FANS_AUTO) => shell.engine.run(|m| {
            m.update_fan_settings(|s, _| s.active = utilify_core::fans::Active::Automatic)
        }),
        Some(a::ACTION_SNOOZE_1H) => {
            if let Some(kind) = kind {
                shell
                    .engine
                    .run(move |m| m.alerts.snooze(kind, Instant::now()));
            }
        }
        Some(a::ACTION_AWAKE_END) => shell.engine.run(|m| m.stop_keep_awake()),
        Some(a::ACTION_AWAKE_EXTEND) => shell.engine.run(|m| {
            let left = m
                .keep_awake
                .session()
                .and_then(|s| s.remaining(Instant::now()))
                .unwrap_or_default();
            let more = left + Duration::from_secs(30 * 60);
            m.start_keep_awake(Mode::For(more), Activation::Manual, None);
        }),
        Some(a::ACTION_OPEN_FANS) => shell.open(Some(Panel::Fans)),
        Some(engine::ACTION_REVEAL) => {
            let id = download_id(tag);
            shell.engine.run(move |m| {
                let Some(d) = id.and_then(|id| m.downloads().get(id).cloned()) else {
                    return;
                };
                if let Err(e) = rune::reveal_path(d.path()) {
                    log::warn!("Showing a download failed: {e}");
                }
            });
        }
        Some(engine::ACTION_RETRY) => {
            let id = download_id(tag);
            shell.engine.run(move |m| {
                if id.is_some() {
                    m.with_downloads(|s| s.resume(id));
                }
            });
        }
        _ => shell.open(Some(panel_for_notification(kind, tag))),
    }
}

/// The download a notification is about.
fn download_id(tag: &str) -> Option<u64> {
    tag.strip_prefix(engine::DOWNLOAD_TAG)?.parse().ok()
}

/// The panel a notification is about: by its [`AlertKind`], or for those
/// the app posts itself, by tag.
///
/// [`AlertKind`]: utilify_core::alerts::AlertKind
fn panel_for_notification(kind: Option<utilify_core::alerts::AlertKind>, tag: &str) -> Panel {
    use utilify_core::alerts::AlertKind as K;
    match kind {
        Some(
            K::FansHighOnBattery
            | K::ThermalPressure
            | K::FanOverheat
            | K::FanHelperLost
            | K::ForeignFanControl,
        ) => Panel::Fans,
        Some(K::LowBatteryAwake | K::LidSleepOnBattery | K::AwakeEndingSoon) => Panel::Awake,
        Some(K::NetworkOffline) => Panel::Network,
        Some(K::StorageRed) => Panel::Storage,
        None => match tag {
            "awake-ended" => Panel::Awake,
            "speed-test" => Panel::Network,
            _ if download_id(tag).is_some() => Panel::Downloads,
            _ => Panel::Overview,
        },
    }
}

/// Start the workbench, or bring it forward. The menu item and the deck's
/// button are off when it isn't there, so a failure here only gets logged.
pub fn open_workbench() {
    if let Err(e) = utilify_core::workbench::open() {
        log::warn!("{e}");
    }
}

/// Flip launch at login. The system holds the state, not our settings.
pub fn toggle_launch_at_login(m: &mut Model) {
    let on = !system::login::enabled().unwrap_or(false);
    match system::login::set(on) {
        Ok(()) => m.clear_problem("login-item"),
        Err(e) => {
            log::warn!("Changing launch at login failed: {e}");
            m.set_problem(Problem {
                id: "login-item",
                status: utilify_core::health::Health::Warn,
                title: format!(
                    "Couldn't turn launch at login {}",
                    if on { "on" } else { "off" }
                ),
                detail: format!(
                    "{e}. Check System Settings › General › Login Items, where \
                     Utilify may need to be allowed."
                ),
                dismissable: true,
            });
        }
    }
}

/// Run a health check's fix (one of `utilify_core::health`'s `FIX_*`).
pub fn run_health_fix(fix: &str) {
    if fix == utilify_core::health::FIX_REVEAL_DATA_DIR
        && let Some(dir) =
            utilify_core::settings::default_path().and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = rune::open_path(&dir) {
            log::warn!("Opening {} failed: {e}", dir.display());
        }
    }
}

/// A speed test's results as text, for the clipboard and `utilifyctl`.
pub fn speed_test_summary(r: &utilify_core::speedtest::SpeedTestResult) -> String {
    let mut out = format!(
        "Download {} Mbps, upload {} Mbps",
        mbps(r.down_bps),
        mbps(r.up_bps)
    );
    let mut latency = Vec::new();
    if let Some(ms) = r.idle_latency_ms {
        latency.push(format!("{ms:.0} ms idle"));
    }
    if let Some(loaded) = loaded_latency_ms(r) {
        latency.push(format!("{loaded:.0} ms loaded"));
        latency.push(latency_grade(loaded).to_string());
    }
    if !latency.is_empty() {
        out.push_str(&format!(", latency {}", latency.join(", ")));
    }
    if let Some(i) = &r.interface {
        out.push_str(&format!(" ({i})"));
    }
    out
}

/// Megabits per second to three digits: `412`, `38.6`, `4.21`.
pub fn mbps(bps: u64) -> String {
    let v = bps as f64 / 1e6;
    if v >= 100.0 {
        format!("{v:.0}")
    } else if v >= 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.2}")
    }
}

/// Latency under load, from the test's round trips per minute.
pub fn loaded_latency_ms(r: &utilify_core::speedtest::SpeedTestResult) -> Option<f64> {
    r.responsiveness_rpm
        .filter(|rpm| *rpm > 0.0)
        .map(|rpm| 60_000.0 / rpm)
}

/// `Good`, `Fair` or `Poor` for a loaded latency.
pub fn latency_grade(loaded_ms: f64) -> &'static str {
    match loaded_ms {
        l if l < 60.0 => "Good",
        l if l < 150.0 => "Fair",
        _ => "Poor",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbps_keeps_three_digits() {
        assert_eq!(mbps(412_300_000), "412");
        assert_eq!(mbps(38_600_000), "38.6");
        assert_eq!(mbps(4_210_000), "4.21");
    }
}
