//! The engine: the app's model on a thread of its own. It holds the
//! sampling [`Monitor`], settings, the stored disk history, the speed test,
//! keep-awake sessions and fan control, and advances them on a timer.
//!
//! Nothing here touches the UI. After every change the engine calls the
//! hook it was started with, on its own thread; the hook redraws the status
//! item and, only while the deck is open, hands it a [`Snapshot`]. With the
//! deck closed a tick is a few counter reads and a strip that usually
//! hasn't changed.
//!
//! Everything else reaches the model through [`Engine::run`] (fire and
//! forget) or [`Engine::ask`] (wait for the answer), which queue a closure
//! for the engine thread.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use utilify_core::alerts::{
    AlertEvent, AlertInputs, AlertKind, Alerts, AwakeInputs, FanInputs, StorageInputs, Thermal,
};
use utilify_core::awake::{
    self, Activation, Assertions, KeepAwake, Kind, Mode, ScreenSaverGate, Session, Signals,
};
use utilify_core::disk::DiskUsage;
use utilify_core::disk_history::{self, DiskHistory};
use utilify_core::downloads::service::{Add, DownloadService};
use utilify_core::downloads::{self, DownloadSettings, State};
use utilify_core::fans::client::HelperPaths;
use utilify_core::fans::service::{FanService, FanSnapshot, SensorDemand};
use utilify_core::fans::{self, FanSettings};
use utilify_core::health::{self, Check, Health};
use utilify_core::history::RatePoint;
use utilify_core::monitor::Monitor;
use utilify_core::net::NetRates;
use utilify_core::power::{self, PowerState};
use utilify_core::settings::{self, Settings};
use utilify_core::speedtest::{self, SpeedTestResult};
use utilify_smc::FanInfo;

pub use crate::notify::{Notice, NoticeAction};

/// How often the power source is read.
const POWER_EVERY: Duration = Duration::from_secs(5);
/// How often the self-checks run, and how long after launch the first does.
const HEALTH_EVERY: Duration = Duration::from_secs(15 * 60);
const HEALTH_FIRST: Duration = Duration::from_secs(5);
/// A failed save is retried this often until it works.
const SAVE_RETRY: Duration = Duration::from_secs(30);

/// Something the user should know about and may be able to fix: a save
/// that failed, a file that had to be set aside. Shown as a banner on
/// Overview and Settings until it clears.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub id: &'static str,
    pub status: Health,
    pub title: String,
    pub detail: String,
    /// Can be closed by hand (it won't clear by itself).
    pub dismissable: bool,
}

/// The files the model saves, retried when a save fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Store {
    Settings,
    Fans,
    Downloads,
    Awake,
    DiskHistory,
}

impl Store {
    fn problem_id(self) -> &'static str {
        match self {
            Store::Settings => "save-settings",
            Store::Fans => "save-fans",
            Store::Downloads => "save-downloads",
            Store::Awake => "save-awake",
            Store::DiskHistory => "save-disk-history",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Store::Settings => "your settings",
            Store::Fans => "your fan presets",
            Store::Downloads => "your download options",
            Store::Awake => "the keep-awake total",
            Store::DiskHistory => "the storage history",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum SpeedTest {
    #[default]
    Idle,
    Running {
        started: Instant,
    },
    Done {
        result: SpeedTestResult,
        finished: Instant,
    },
    Failed(String),
}

pub struct Model {
    /// For work that comes back later: the speed test, the self-checks.
    engine: Engine,
    pub monitor: Monitor,
    pub settings: Settings,
    settings_path: Option<PathBuf>,
    /// Shared with the snapshots, so handing one out doesn't copy a month
    /// of samples.
    pub disk_history: Arc<DiskHistory>,
    disk_history_path: Option<PathBuf>,
    pub speed_test: SpeedTest,
    /// Set to stop the running test; each run gets its own flag.
    speed_test_cancel: Option<Arc<AtomicBool>>,
    /// What the speed test showed before the current run, restored on cancel.
    speed_test_before: SpeedTest,
    /// Runs started so far, and the one whose state [`Model::speed_test`]
    /// shows (0 for none), so a waiting `utilifyctl` can tell its own
    /// result from one a cancel put back.
    speed_test_runs: u64,
    pub speed_test_run: u64,
    speed_test_before_run: u64,
    /// The notification rules, and the system thermal state they watch
    /// (read every tick).
    pub alerts: Alerts,
    pub thermal: Thermal,
    pub keep_awake: KeepAwake,
    awake_path: Option<PathBuf>,
    /// Held while a keep-awake session runs.
    assertions: Assertions,
    screen_saver: ScreenSaverGate,
    /// Watched by "While File Is Downloading".
    downloads_dir: Option<PathBuf>,
    /// The latest fan and sensor readings, and the helper's state.
    pub fans: FanSnapshot,
    pub fan_settings: FanSettings,
    fan_settings_path: Option<PathBuf>,
    fan_service: Option<FanService>,
    /// Last sensor demand sent to the fan thread.
    fan_sensors_wanted: SensorDemand,
    /// When `utilifyctl` last asked for the sensors; they're read for a
    /// while after ([`crate::control::SENSORS_FOR`]).
    pub cli_sensors_at: Option<Instant>,
    /// The download list as the download thread last showed it. `None`
    /// until it has.
    downloads: Option<Arc<downloads::Snapshot>>,
    pub download_settings: DownloadSettings,
    download_settings_path: Option<PathBuf>,
    download_service: Option<DownloadService>,
    pub power: PowerState,
    power_read_at: Option<Instant>,
    /// The last self-check results, and when they ran.
    pub health: Vec<Check>,
    pub health_at: Option<Instant>,
    health_running: bool,
    started: Instant,
    pub problems: Vec<Problem>,
    /// Saves that failed, and when the last retry was.
    unsaved: std::collections::HashSet<Store>,
    retried_at: Option<Instant>,
}

impl Model {
    fn new(engine: Engine, settings: Settings, settings_path: Option<PathBuf>) -> Self {
        let disk_history_path = disk_history::default_path();
        let awake_path = awake::default_path();
        let fan_settings_path = fans::default_path();
        let download_settings_path = downloads::default_path();
        Self {
            engine,
            monitor: Monitor::default(),
            settings,
            settings_path,
            disk_history: disk_history_path
                .as_deref()
                .map(disk_history::load)
                .map(Arc::new)
                .unwrap_or_default(),
            disk_history_path,
            speed_test: SpeedTest::Idle,
            speed_test_cancel: None,
            speed_test_before: SpeedTest::Idle,
            speed_test_runs: 0,
            speed_test_run: 0,
            speed_test_before_run: 0,
            alerts: Alerts::new(),
            thermal: Thermal::Nominal,
            keep_awake: KeepAwake::with_total(
                awake_path
                    .as_deref()
                    .map(awake::load_total)
                    .unwrap_or_default(),
            ),
            awake_path,
            assertions: Assertions::default(),
            screen_saver: ScreenSaverGate::default(),
            downloads_dir: awake::downloads_dir(),
            fans: FanSnapshot::default(),
            fan_settings: fan_settings_path
                .as_deref()
                .map(fans::load)
                .unwrap_or_default(),
            fan_settings_path,
            fan_service: None,
            fan_sensors_wanted: SensorDemand::None,
            cli_sensors_at: None,
            downloads: None,
            download_settings: download_settings_path
                .as_deref()
                .map(downloads::load)
                .unwrap_or_default(),
            download_settings_path,
            download_service: None,
            power: power::read(),
            power_read_at: Some(Instant::now()),
            health: Vec::new(),
            health_at: None,
            health_running: false,
            started: Instant::now(),
            problems: recovered_problems(),
            unsaved: Default::default(),
            retried_at: None,
        }
    }

    /// Record a problem, replacing one with the same id.
    pub fn set_problem(&mut self, problem: Problem) {
        match self.problems.iter_mut().find(|p| p.id == problem.id) {
            Some(p) => *p = problem,
            None => self.problems.push(problem),
        }
    }

    pub fn clear_problem(&mut self, id: &str) {
        self.problems.retain(|p| p.id != id);
    }

    /// Write one store now. A failure becomes a [`Problem`] and is retried
    /// every [`SAVE_RETRY`]; the next success clears it.
    fn save(&mut self, store: Store) {
        let result = match store {
            Store::Settings => self
                .settings_path
                .as_ref()
                .map(|p| settings::save(p, &self.settings)),
            Store::Fans => self
                .fan_settings_path
                .as_ref()
                .map(|p| fans::save(p, &self.fan_settings)),
            Store::Downloads => self
                .download_settings_path
                .as_ref()
                .map(|p| downloads::save(p, &self.download_settings)),
            Store::Awake => self
                .awake_path
                .as_ref()
                .map(|p| awake::save_total(p, self.keep_awake.total())),
            Store::DiskHistory => self
                .disk_history_path
                .as_ref()
                .map(|p| disk_history::save(p, &self.disk_history)),
        };
        match result {
            None | Some(Ok(())) => {
                if self.unsaved.remove(&store) {
                    log::info!("Saved {} after an earlier failure", store.what());
                }
                self.clear_problem(store.problem_id());
            }
            Some(Err(e)) => {
                log::warn!("Saving {} failed: {e}", store.what());
                self.unsaved.insert(store);
                self.set_problem(Problem {
                    id: store.problem_id(),
                    status: Health::Fail,
                    title: format!("Couldn't save {}", store.what()),
                    detail: format!(
                        "{}. Changes are kept while Utilify runs and saved as soon as \
                         this works; retrying every {} s.",
                        save_error(&e),
                        SAVE_RETRY.as_secs()
                    ),
                    dismissable: false,
                });
            }
        }
    }

    /// Retry failed saves, at most every [`SAVE_RETRY`].
    fn retry_saves(&mut self, now: Instant) {
        if self.unsaved.is_empty() {
            self.retried_at = None;
            return;
        }
        // The first failure starts the clock; retry once it's run out.
        let since = *self.retried_at.get_or_insert(now);
        if now.duration_since(since) < SAVE_RETRY {
            return;
        }
        self.retried_at = Some(now);
        let stores: Vec<Store> = self.unsaved.iter().copied().collect();
        for store in stores {
            self.save(store);
        }
    }

    fn read_power(&mut self, now: Instant) {
        if self
            .power_read_at
            .is_some_and(|t| now.duration_since(t) < POWER_EVERY)
        {
            return;
        }
        self.power_read_at = Some(now);
        // Keep the last good reading: a failed one would look like AC.
        if let Some(p) = power::try_read() {
            self.power = p;
        }
    }

    /// Whether the self-checks are due: shortly after launch, then every
    /// [`HEALTH_EVERY`].
    pub fn health_due(&self, now: Instant) -> bool {
        !self.health_running
            && match self.health_at {
                None => now.duration_since(self.started) >= HEALTH_FIRST,
                Some(t) => now.duration_since(t) >= HEALTH_EVERY,
            }
    }

    pub fn health_running(&self) -> bool {
        self.health_running
    }

    /// Run the self-checks on a thread of their own, then add the app's:
    /// the fan helper, launch at login.
    pub fn run_health(&mut self) {
        if self.health_running {
            return;
        }
        self.health_running = true;
        let engine = self.engine.clone();
        spawn("health", move || {
            let mut checks = health::run_core_checks();
            engine.run(move |m| {
                checks.extend(m.app_checks());
                for c in &checks {
                    if c.status != Health::Ok {
                        log::warn!("Health check {}: {}", c.name, c.detail);
                    }
                }
                m.health = checks;
                m.health_at = Some(Instant::now());
                m.health_running = false;
            });
        });
    }

    /// Checks only the app can make.
    fn app_checks(&self) -> Vec<Check> {
        use utilify_core::fans::controller::HelperStatus;
        let check = |id, name: &str, status, detail: &str| Check {
            id,
            name: name.into(),
            status,
            detail: detail.into(),
            fix: None,
        };
        let helper = match &self.fans.helper {
            HelperStatus::Ready => check("fan-helper", "Fan helper", Health::Ok, "Connected"),
            HelperStatus::Unknown => {
                check("fan-helper", "Fan helper", Health::Ok, "Still connecting")
            }
            HelperStatus::Unsupported => check(
                "fan-helper",
                "Fan helper",
                Health::Ok,
                "Not needed: fans are read-only on this Mac",
            ),
            HelperStatus::NotInstalled => check(
                "fan-helper",
                "Fan helper",
                Health::Warn,
                "Not installed; fan speeds can't be set",
            ),
            HelperStatus::NotRunning => check(
                "fan-helper",
                "Fan helper",
                Health::Warn,
                "Installed but not running",
            ),
            HelperStatus::PermissionDenied => check(
                "fan-helper",
                "Fan helper",
                Health::Warn,
                "Only admin users can set fan speeds",
            ),
            HelperStatus::Broken(e) => check("fan-helper", "Fan helper", Health::Fail, e),
        };
        let sensors = match self.fans.read_at {
            Some(t) if t.elapsed() > Duration::from_secs(30) => check(
                "fan-readings",
                "Fan and sensor readings",
                Health::Fail,
                "No new reading for over 30 s",
            ),
            Some(_) => check(
                "fan-readings",
                "Fan and sensor readings",
                Health::Ok,
                "Updating",
            ),
            None => check(
                "fan-readings",
                "Fan and sensor readings",
                Health::Warn,
                "No reading yet",
            ),
        };
        let login = match crate::system::login::enabled_cached() {
            Some(true) => check("login-item", "Launch at login", Health::Ok, "On"),
            Some(false) => check("login-item", "Launch at login", Health::Ok, "Off"),
            None => check(
                "login-item",
                "Launch at login",
                Health::Ok,
                "Needs macOS 13 and the bundled app",
            ),
        };
        vec![helper, sensors, login]
    }

    /// Start the fan thread; its snapshots land in [`Model::fans`].
    fn start_fans(&mut self) {
        let tx = self.engine.tx.clone();
        self.fan_service = Some(FanService::spawn(
            self.fan_settings.clone(),
            helper_paths(),
            move |snapshot| {
                let _ = tx.send(Msg::Fans(Box::new(snapshot)));
            },
        ));
    }

    /// Start the download thread. It takes up what the last launch left
    /// unfinished, and sleeps when there's nothing to do.
    fn start_downloads(&mut self) {
        let tx = self.engine.tx.clone();
        self.download_service = Some(DownloadService::spawn(
            self.download_settings.clone(),
            downloads::default_queue_path(),
            move |snapshot| {
                let _ = tx.send(Msg::Downloads(Box::new(snapshot)));
            },
        ));
    }

    /// Every download.
    pub fn downloads(&self) -> Arc<downloads::Snapshot> {
        self.downloads.clone().unwrap_or_default()
    }

    /// Take in a new download list. Returns what to post about it.
    fn set_downloads(&mut self, new: downloads::Snapshot) -> Vec<Notice> {
        match &new.save_error {
            Some(e) => self.set_problem(Problem {
                id: "save-download-list",
                status: Health::Fail,
                title: "Couldn't save the download list".into(),
                detail: format!("{e}. Downloads go on, but quitting now would lose track of them."),
                dismissable: false,
            }),
            None => self.clear_problem("save-download-list"),
        }
        let new = Arc::new(new);
        let notices = match self.downloads.replace(new.clone()) {
            Some(old) => download_notices(&old, &new, disk_history::unix_now()),
            // What the last launch left: nothing that happened just now.
            None => Vec::new(),
        };
        if self.settings.notify_enabled && self.settings.notify_download {
            notices
        } else {
            Vec::new()
        }
    }

    /// Start downloads. Their ids, in order.
    pub fn add_downloads(&mut self, adds: Vec<Add>) -> Vec<u64> {
        match &mut self.download_service {
            Some(s) => adds.into_iter().map(|a| s.add(a)).collect(),
            None => Vec::new(),
        }
    }

    /// Pause, resume or remove downloads.
    pub fn with_downloads(&self, f: impl FnOnce(&DownloadService)) {
        if let Some(s) = &self.download_service {
            f(s);
        }
    }

    /// Change the download options or presets, persist them, and apply them
    /// now, to running downloads too.
    pub fn update_download_settings(&mut self, f: impl FnOnce(&mut DownloadSettings)) {
        f(&mut self.download_settings);
        self.save(Store::Downloads);
        if let Some(s) = &self.download_service {
            s.set_settings(self.download_settings.clone());
        }
    }

    /// The fans as last read, for edits that depend on them.
    pub fn fan_infos(&self) -> Vec<FanInfo> {
        self.fans.fans.iter().map(|f| f.info).collect()
    }

    /// Change the fan presets or controls, persist them, and apply them now.
    pub fn update_fan_settings(&mut self, f: impl FnOnce(&mut FanSettings, &[FanInfo])) {
        let infos = self.fan_infos();
        f(&mut self.fan_settings, &infos);
        self.save(Store::Fans);
        if let Some(service) = &self.fan_service {
            service.set_settings(self.fan_settings.clone());
        }
    }

    /// Tell the fan thread which sensors to read every tick: all of them
    /// while the deck or `utilifyctl` shows them, the one the menu bar
    /// shows, or (when nothing shows them) only what a fan curve needs.
    fn sync_sensor_demand(&mut self) {
        let cli = self
            .cli_sensors_at
            .is_some_and(|t| t.elapsed() < crate::control::SENSORS_FOR);
        // Picking sensors is Apple Silicon only; elsewhere it's all or none.
        let picks = cfg!(all(target_os = "macos", target_arch = "aarch64"));
        let demand = if cli || (self.engine.watching() && (self.engine.sensor_list() || !picks)) {
            SensorDemand::All
        } else if self.engine.watching() {
            // The headline temperature: the menu bar's sensor, else the
            // CPU core average, as the deck picks it.
            SensorDemand::Live(vec![self.settings.menu_temp_sensor.clone()])
        } else if self.settings.show_temp {
            SensorDemand::Only(vec![self.settings.menu_temp_sensor.clone()])
        } else {
            SensorDemand::None
        };
        if demand != self.fan_sensors_wanted
            && let Some(service) = &self.fan_service
        {
            service.want_sensors(demand.clone());
            self.fan_sensors_wanted = demand;
        }
    }

    /// `utilifyctl` asked for the sensors: read them all for a while.
    pub fn want_sensors_for_cli(&mut self) {
        self.cli_sensors_at = Some(Instant::now());
        self.sync_sensor_demand();
    }

    /// Sample the OS counters, advance the keep-awake session, and store
    /// disk usage when a sample is due. Returns what to post and take back
    /// in Notification Center.
    pub fn tick(&mut self, now: Instant) -> Outbox {
        self.thermal = thermal_state();
        self.monitor.tick(now);
        self.sync_sensor_demand();
        if self.health_due(now) {
            self.run_health();
        }
        let mut out = Outbox::default();
        let signals = self.awake_signals();
        if self.keep_awake.tick(now, &signals) {
            log::info!("Keep-awake session ended");
            if self.settings.notify_enabled && self.settings.awake_notify_end {
                out.post.push(Notice {
                    tag: "awake-ended".into(),
                    title: "Keep-awake session ended".into(),
                    body: "Your Mac can sleep normally again.".into(),
                    actions: Vec::new(),
                });
            }
        }
        self.sync_awake();
        self.screen_saver_check();
        if let Some(disk) = self.monitor.disk()
            && Arc::make_mut(&mut self.disk_history).record(disk_history::unix_now(), disk)
        {
            self.save(Store::DiskHistory);
        }
        self.read_power(now);
        self.retry_saves(now);
        for event in self
            .alerts
            .tick(&self.alert_inputs(now), &self.settings.alert_prefs())
        {
            match event {
                AlertEvent::Post(a) => out.post.push(Notice {
                    tag: a.kind.tag().into(),
                    title: a.title.into(),
                    body: a.body.into(),
                    actions: a
                        .actions
                        .into_iter()
                        .map(|(id, label)| NoticeAction {
                            id: id.into(),
                            label: label.into(),
                        })
                        .collect(),
                }),
                AlertEvent::Retract(kind) => out.retract.push(kind.tag()),
            }
        }
        out
    }

    /// What the notification rules look at this tick.
    fn alert_inputs(&self, now: Instant) -> AlertInputs {
        let (_, red) = self.settings.storage_thresholds();
        AlertInputs {
            now,
            power: self.power,
            fans: FanInputs::from_snapshot(&self.fans, &self.fan_settings.active),
            thermal: self.thermal,
            awake: AwakeInputs::from_keep_awake(&self.keep_awake, self.settings.awake_allow(), now),
            online: self.monitor.rates().link.is_some(),
            storage: StorageInputs {
                used: self.monitor.disk().map(|d| d.used_fraction()),
                red,
            },
        }
    }

    /// Every notification the rules may have posted: on quit they no
    /// longer apply (the fans go back to automatic, the session ends).
    pub fn alert_tags() -> impl Iterator<Item = &'static str> {
        AlertKind::ALL.into_iter().map(AlertKind::tag)
    }

    /// Only what the running session's mode needs is looked up.
    fn awake_signals(&self) -> Signals {
        let mode = self.keep_awake.session().map(|s| s.mode);
        Signals {
            down_rate: self.monitor.rates().down,
            file_downloading: mode == Some(Mode::WhileFileDownloading)
                && (self.downloads.as_ref().is_some_and(|d| d.active() > 0)
                    || self
                        .downloads_dir
                        .as_deref()
                        .is_some_and(awake::downloads_in_progress)),
            app_running: matches!(mode, Some(Mode::WhileApp(pid)) if awake::process_alive(pid)),
        }
    }

    /// "Allow screen saver after N min": blocking display sleep also blocks
    /// the screen saver, so start it ourselves once the user is idle that
    /// long.
    fn screen_saver_check(&mut self) {
        let watching = self.keep_awake.is_active()
            && !self.settings.awake_allow_display_sleep
            && self.settings.awake_screen_saver;
        let idle = if watching {
            awake::idle_time()
        } else {
            Duration::ZERO
        };
        if self
            .screen_saver
            .update(idle, self.settings.awake_screen_saver_after())
        {
            log::info!("Idle for {} s; starting the screen saver", idle.as_secs());
            awake::start_screen_saver();
        }
    }

    /// Start a speed test in the background, unless one is running.
    pub fn start_speed_test(&mut self) {
        if matches!(self.speed_test, SpeedTest::Running { .. }) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.speed_test_cancel = Some(cancel.clone());
        self.speed_test_runs += 1;
        self.speed_test_before_run =
            std::mem::replace(&mut self.speed_test_run, self.speed_test_runs);
        self.speed_test_before = std::mem::replace(
            &mut self.speed_test,
            SpeedTest::Running {
                started: Instant::now(),
            },
        );
        let engine = self.engine.clone();
        spawn("speed-test", move || {
            let result = speedtest::run(&cancel);
            engine.clone().run(move |m| {
                // A cancelled run already restored the previous state.
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                m.speed_test_cancel = None;
                m.speed_test = match result {
                    Ok(result) => SpeedTest::Done {
                        result,
                        finished: Instant::now(),
                    },
                    Err(e) => {
                        log::warn!("Speed test failed: {e}");
                        SpeedTest::Failed(e.to_string())
                    }
                };
                // Closed the deck while it ran: say how it went.
                if m.settings.alert_prefs().allows_speed_test() && !engine.watching() {
                    let (title, body) = match &m.speed_test {
                        SpeedTest::Done { result, .. } => (
                            "Speed test finished",
                            format!(
                                "↓ {} · ↑ {}",
                                utilify_core::format::bits_per_sec(result.down_bps),
                                utilify_core::format::bits_per_sec(result.up_bps)
                            ),
                        ),
                        _ => (
                            "Speed test didn't finish",
                            "Open the network panel to try again.".to_string(),
                        ),
                    };
                    crate::notify::post(&Notice {
                        tag: "speed-test".into(),
                        title: title.into(),
                        body,
                        actions: Vec::new(),
                    });
                }
            });
        });
    }

    /// Stop the running test and go back to what was shown before it.
    pub fn cancel_speed_test(&mut self) {
        let Some(cancel) = self.speed_test_cancel.take() else {
            return;
        };
        cancel.store(true, Ordering::Relaxed);
        self.speed_test = std::mem::take(&mut self.speed_test_before);
        self.speed_test_run = self.speed_test_before_run;
    }

    /// Start a keep-awake session, replacing a running one. `subject` names
    /// the app for [`Mode::WhileApp`].
    pub fn start_keep_awake(
        &mut self,
        mode: Mode,
        activation: Activation,
        subject: Option<String>,
    ) {
        self.keep_awake.start(Session::new(
            mode,
            activation,
            subject,
            Instant::now(),
            awake::local_secs_of_day(),
        ));
        self.sync_awake();
    }

    pub fn stop_keep_awake(&mut self) {
        self.keep_awake.stop(Instant::now());
        self.sync_awake();
    }

    /// On quit: end the session so its last stretch is saved, release the
    /// assertion, put the fans back to automatic, and save how far the
    /// downloads got.
    fn shutdown(&mut self) {
        self.keep_awake.stop(Instant::now());
        self.sync_awake();
        if let Some(service) = self.fan_service.take()
            && !service.shutdown(Duration::from_secs(2))
        {
            // The helper restores them when our connection closes anyway.
            log::warn!("The fan thread didn't stop in time");
        }
        if let Some(service) = self.download_service.take()
            && !service.shutdown(Duration::from_secs(2))
        {
            log::warn!("The download thread didn't stop in time");
        }
    }

    /// Hold the power assertions the session and settings call for, and
    /// save the awake total when due.
    fn sync_awake(&mut self) {
        let want = if self.keep_awake.is_active() {
            Kind::needed(self.settings.awake_allow())
        } else {
            Vec::new()
        };
        self.assertions.sync(&want);
        if self.keep_awake.take_save_due() {
            self.save(Store::Awake);
        }
    }

    pub fn update_settings(&mut self, f: impl FnOnce(&mut Settings)) {
        f(&mut self.settings);
        self.sync_awake();
        self.save(Store::Settings);
        self.sync_sensor_demand();
    }
}

/// What to post when the list goes from `old` to `new`: downloads that
/// finished or gave up in between.
fn download_notices(old: &downloads::Snapshot, new: &downloads::Snapshot, now: u64) -> Vec<Notice> {
    let just_ended = |d: &&downloads::Download| {
        matches!(d.state, State::Done | State::Failed)
            && match old.get(d.id) {
                Some(before) => before.state != d.state,
                // Over before it was ever shown, unless it's an old one that
                // an Undo brought back.
                None => now.saturating_sub(d.added) < 10,
            }
    };
    new.list
        .iter()
        .filter(just_ended)
        .map(|d| match d.state {
            State::Done => Notice {
                tag: format!("{DOWNLOAD_TAG}{}", d.id),
                title: "Download finished".into(),
                body: format!(
                    "{} · {}",
                    d.name,
                    utilify_core::format::bytes(d.size.unwrap_or(d.done))
                ),
                actions: vec![NoticeAction {
                    id: ACTION_REVEAL.into(),
                    label: "Show in Finder".into(),
                }],
            },
            _ => Notice {
                tag: format!("{DOWNLOAD_TAG}{}", d.id),
                title: "Download failed".into(),
                body: format!("{}: {}", d.name, d.error.as_deref().unwrap_or("stopped")),
                actions: vec![NoticeAction {
                    id: ACTION_RETRY.into(),
                    label: "Try Again".into(),
                }],
            },
        })
        .collect()
}

/// A download's notifications are tagged with this and its id.
pub const DOWNLOAD_TAG: &str = "download-";
pub const ACTION_REVEAL: &str = "download-reveal";
pub const ACTION_RETRY: &str = "download-retry";

/// Files that didn't parse at launch and were set aside, as one notice.
fn recovered_problems() -> Vec<Problem> {
    let files = utilify_core::take_recovered_files();
    if files.is_empty() {
        return Vec::new();
    }
    let names: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect();
    vec![Problem {
        id: "recovered-files",
        status: Health::Warn,
        title: "Some saved data couldn't be read".into(),
        detail: format!(
            "Utilify started those parts fresh and kept the damaged copies next to \
             the originals: {}.",
            names.join(", ")
        ),
        dismissable: true,
    }]
}

/// An I/O error in words: the disk is full, no permission, or the error.
fn save_error(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(28) => "The disk is full".into(),
        Some(13) | Some(1) => "Utilify isn't allowed to write to its data folder".into(),
        Some(30) => "The data folder is on a read-only disk".into(),
        _ => {
            let mut s = e.to_string();
            if let Some(first) = s.get(..1) {
                s = first.to_uppercase() + &s[1..];
            }
            s
        }
    }
}

/// The helper's socket. Debug builds can point it elsewhere with
/// UTILIFY_DEV_FAN_SOCKET, e.g. at `utilify-fanhelper --fake --no-root-check
/// --socket /tmp/fans.sock`, to try fan control without touching the fans.
fn helper_paths() -> HelperPaths {
    #[cfg(debug_assertions)]
    if let Some(socket) = std::env::var_os("UTILIFY_DEV_FAN_SOCKET") {
        return HelperPaths {
            socket: socket.into(),
            plist: None,
        };
    }
    HelperPaths::default()
}

/// Notifications to post and to take back, from one [`Model::tick`].
#[derive(Default)]
pub struct Outbox {
    pub post: Vec<Notice>,
    pub retract: Vec<&'static str>,
}

/// What the deck draws from: a copy of the model's readable parts, made
/// only while the deck is open.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub at: Instant,
    pub settings: Settings,
    pub rates: NetRates,
    /// Recent rates, oldest first (up to `monitor::HISTORY_LEN`).
    pub history: Vec<RatePoint>,
    /// Bytes (received, sent) since launch.
    pub totals: (u64, u64),
    pub disk: Option<DiskUsage>,
    pub disk_history: Arc<DiskHistory>,
    pub speed_test: SpeedTest,
    pub thermal: Thermal,
    pub awake: Option<Session>,
    /// The running session in words, e.g. "42 min left".
    pub awake_status: Option<String>,
    /// Time kept awake over all sessions.
    pub awake_total: Duration,
    pub fans: FanSnapshot,
    pub fan_settings: FanSettings,
    pub downloads: Arc<downloads::Snapshot>,
    /// When this was taken, in seconds since 1970, as downloads note it.
    pub downloads_at: u64,
    pub download_settings: DownloadSettings,
    pub power: PowerState,
    pub health: Vec<Check>,
    pub health_at: Option<Instant>,
    pub health_running: bool,
    pub problems: Vec<Problem>,
    /// Launch at login (`None`: not available in this build or macOS).
    pub login: Option<bool>,
    pub workbench_available: bool,
}

impl Model {
    pub fn snapshot(&self) -> Snapshot {
        let now = Instant::now();
        Snapshot {
            at: now,
            settings: self.settings.clone(),
            rates: self.monitor.rates().clone(),
            history: self
                .monitor
                .history()
                .tail(utilify_core::monitor::HISTORY_LEN),
            totals: self.monitor.session_totals(),
            disk: self.monitor.disk(),
            disk_history: self.disk_history.clone(),
            speed_test: self.speed_test.clone(),
            thermal: self.thermal,
            awake: self.keep_awake.session().cloned(),
            awake_status: self.keep_awake.status(now),
            awake_total: self.keep_awake.total(),
            fans: self.fans.clone(),
            fan_settings: self.fan_settings.clone(),
            downloads: self.downloads(),
            downloads_at: disk_history::unix_now(),
            download_settings: self.download_settings.clone(),
            power: self.power,
            health: self.health.clone(),
            health_at: self.health_at,
            health_running: self.health_running,
            problems: self.problems.clone(),
            login: crate::system::login::enabled_cached(),
            workbench_available: utilify_core::workbench::is_available(),
        }
    }
}

type Job = Box<dyn FnOnce(&mut Model) + Send>;

enum Msg {
    Job(Job),
    Fans(Box<FanSnapshot>),
    Downloads(Box<downloads::Snapshot>),
    /// The deck opened or closed.
    Watching,
    Shutdown(mpsc::Sender<()>),
}

/// The handle to the engine thread. Cheap to clone.
#[derive(Clone)]
pub struct Engine {
    tx: mpsc::Sender<Msg>,
    watching: Arc<AtomicBool>,
    /// The open deck shows every sensor (the zoomed thermal instrument).
    sensor_list: Arc<AtomicBool>,
}

impl Engine {
    /// Start the engine. `on_change` runs on its thread after every tick and
    /// every change, with the model and whether the deck is open.
    pub fn start(
        settings: Settings,
        settings_path: Option<PathBuf>,
        mut on_change: impl FnMut(&Model, bool) + Send + 'static,
    ) -> Engine {
        let (tx, rx) = mpsc::channel();
        let engine = Engine {
            tx,
            watching: Arc::new(AtomicBool::new(false)),
            sensor_list: Arc::new(AtomicBool::new(false)),
        };
        let handle = engine.clone();
        spawn("engine", move || {
            let mut model = Model::new(handle.clone(), settings, settings_path);
            model.start_fans();
            model.start_downloads();
            let mut next = Instant::now();
            loop {
                let now = Instant::now();
                if now >= next {
                    let out = model.tick(now);
                    for tag in out.retract {
                        log::info!("Retracting notification {tag}");
                        crate::notify::retract(tag);
                    }
                    for notice in &out.post {
                        log::info!("Notifying: {}", notice.title);
                        crate::notify::post(notice);
                    }
                    on_change(&model, handle.watching());
                    // From the deadline, not from now, so ticks don't drift;
                    // after a sleep or a long stall, start over.
                    next += model.settings.interval();
                    if next <= now {
                        next = now + model.settings.interval();
                    }
                    continue;
                }
                match rx.recv_timeout(next - now) {
                    Ok(Msg::Job(job)) => {
                        job(&mut model);
                        // A new interval applies from now.
                        next = next.min(Instant::now() + model.settings.interval());
                        on_change(&model, handle.watching());
                    }
                    Ok(Msg::Fans(snapshot)) => {
                        model.fans = *snapshot;
                        // The strip picks it up on the next tick; only an
                        // open deck needs it sooner.
                        if handle.watching() {
                            on_change(&model, true);
                        }
                    }
                    Ok(Msg::Downloads(snapshot)) => {
                        let notices = model.set_downloads(*snapshot);
                        if handle.watching() {
                            on_change(&model, true);
                        } else {
                            for notice in &notices {
                                log::info!("Notifying: {}", notice.title);
                                crate::notify::post(notice);
                            }
                        }
                    }
                    Ok(Msg::Watching) => {
                        model.sync_sensor_demand();
                        on_change(&model, handle.watching());
                    }
                    Ok(Msg::Shutdown(done)) => {
                        model.shutdown();
                        let _ = done.send(());
                        return;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        engine
    }

    /// Change the model on the engine thread. Returns straight away.
    pub fn run(&self, f: impl FnOnce(&mut Model) + Send + 'static) {
        let _ = self.tx.send(Msg::Job(Box::new(f)));
    }

    /// Run `f` on the engine thread and wait for its answer (`None` if the
    /// engine didn't answer in `within`).
    pub fn ask<R: Send + 'static>(
        &self,
        within: Duration,
        f: impl FnOnce(&mut Model) -> R + Send + 'static,
    ) -> Option<R> {
        let (tx, rx) = mpsc::channel();
        self.run(move |m| {
            let _ = tx.send(f(m));
        });
        rx.recv_timeout(within).ok()
    }

    /// Whether the deck is open.
    pub fn watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed)
    }

    /// The deck opened or closed: start or stop making snapshots and
    /// reading the sensors every second.
    pub fn set_watching(&self, on: bool) {
        if self.watching.swap(on, Ordering::Relaxed) != on {
            let _ = self.tx.send(Msg::Watching);
        }
    }

    /// Whether the deck shows every sensor. Reading them all costs twice
    /// what the headline temperature does, so the rest of the deck makes do
    /// with that.
    pub fn show_sensor_list(&self, on: bool) {
        if self.sensor_list.swap(on, Ordering::Relaxed) != on {
            let _ = self.tx.send(Msg::Watching);
        }
    }

    /// See [`Engine::show_sensor_list`].
    pub fn sensor_list(&self) -> bool {
        self.sensor_list.load(Ordering::Relaxed)
    }

    /// On quit: end the keep-awake session, fans back to automatic. Waits
    /// up to `within`.
    pub fn shutdown(&self, within: Duration) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Msg::Shutdown(tx)).is_ok() {
            let _ = rx.recv_timeout(within);
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::error!("Starting the {name} thread failed: {e}");
    }
}

/// `NSProcessInfo.thermalState`.
#[cfg(target_os = "macos")]
fn thermal_state() -> Thermal {
    use objc2_foundation::{NSProcessInfo, NSProcessInfoThermalState as T};
    match NSProcessInfo::processInfo().thermalState() {
        T::Fair => Thermal::Fair,
        T::Serious => Thermal::Serious,
        T::Critical => Thermal::Critical,
        _ => Thermal::Nominal,
    }
}

#[cfg(not(target_os = "macos"))]
fn thermal_state() -> Thermal {
    Thermal::Nominal
}

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_core::downloads::{Download, Snapshot as List};

    #[test]
    fn a_download_is_announced_once_when_it_ends() {
        let d = |id, state, added| Download {
            id,
            url: "https://a.com/x".into(),
            name: format!("{id}.zip"),
            dir: "/tmp".into(),
            state,
            size: Some(2_000_000),
            done: 0,
            rate: 0.0,
            connections: 0,
            pieces: Vec::new(),
            heads: Vec::new(),
            error: (state == State::Failed).then(|| "The file isn't there (404)".into()),
            note: None,
            added,
            finished: None,
        };
        let list = |list: Vec<Download>| List {
            list,
            save_error: None,
        };
        let before = list(vec![
            d(1, State::Running, 0),
            d(2, State::Running, 0),
            d(3, State::Done, 0),
        ]);
        let after = list(vec![
            d(1, State::Done, 0),
            d(2, State::Failed, 0),
            d(3, State::Done, 0),
            // Failed at once, and an old one brought back by Undo.
            d(4, State::Failed, 999),
            d(5, State::Done, 10),
        ]);
        let notices = download_notices(&before, &after, 1_000);
        let tags: Vec<&str> = notices.iter().map(|n| n.tag.as_str()).collect();
        assert_eq!(tags, ["download-1", "download-2", "download-4"]);
        assert_eq!(notices[0].body, "1.zip · 2.00 MB");
        assert_eq!(notices[1].body, "2.zip: The file isn't there (404)");
        assert!(download_notices(&after, &after, 1_000).is_empty());
    }
}
