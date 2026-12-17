//! The app's end of `utilifyctl`: a socket server ([`utilify_core::ipc`])
//! whose requests run on the engine thread, through the same model methods
//! as the menu and the deck, so the status item and the deck pick up every
//! change the CLI makes straight away.

use crate::deck::Panel;
use crate::engine::{Model, SpeedTest};
use crate::{Shell, system};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use utilify_core::awake::{Activation, Mode};
use utilify_core::downloads::service::{Add, DownloadService};
use utilify_core::downloads::{DownloadSettings, Opt, State, names};
use utilify_core::fans::controller::HelperStatus;
use utilify_core::fans::{self, Active, Control};
use utilify_core::ipc::{self, AwakeMode, Request, Response};
use utilify_core::settings::Settings;
use utilify_core::{disk_history, sensors, speedtest, workbench};

/// How long a request may wait for the engine.
const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// A CLI asking for sensors keeps them read for this long after.
pub const SENSORS_FOR: Duration = Duration::from_secs(10);
/// The temperatures a fan curve may span, as in the deck.
const CURVE_C: std::ops::RangeInclusive<f32> = 20.0..=110.0;
/// The longest session the CLI starts, as in the deck.
const FOR_MAX_MINS: u32 = 24 * 60;

/// Whether this copy owns the socket (and so removes it on quit).
static SERVING: AtomicBool = AtomicBool::new(false);

/// Start answering on the socket.
pub fn start(shell: &'static Shell) {
    let Some(path) = ipc::socket_path() else {
        log::warn!("No data folder, so no CLI socket");
        return;
    };
    let listener = match ipc::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            log::warn!("Not serving the CLI at {}: {e}", path.display());
            return;
        }
    };
    SERVING.store(true, Ordering::Relaxed);
    log::info!("Serving the CLI at {}", path.display());
    ipc::serve(listener, move |request| {
        // Whoever sets `claimed` first decides the request's fate: the
        // engine (it runs, and the answer is awaited however long it takes)
        // or this thread giving up after `ANSWER_WITHIN` (it never runs).
        // So a request the CLI was told timed out can't take effect later.
        let claimed = std::sync::Arc::new(AtomicBool::new(false));
        let theirs = claimed.clone();
        let (reply, answer) = std::sync::mpsc::channel();
        shell.engine.run(move |m| {
            if !claim(&theirs) {
                log::warn!("Dropped a CLI request that waited too long");
                return;
            }
            let _ = reply.send(handle(request, m, shell));
        });
        match answer.recv_timeout(ANSWER_WITHIN) {
            Ok(r) => r,
            Err(_) if claim(&claimed) => {
                Response::error("Utilify didn't answer in time; nothing was changed")
            }
            // The engine took it just now: its answer is on the way.
            Err(_) => answer
                .recv()
                .unwrap_or_else(|_| Response::error("Utilify is quitting")),
        }
    });
}

fn claim(flag: &AtomicBool) -> bool {
    flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

/// On quit: take the socket away so the CLI says Utilify isn't running.
pub fn stop() {
    if SERVING.swap(false, Ordering::Relaxed)
        && let Some(path) = ipc::socket_path()
    {
        let _ = std::fs::remove_file(path);
    }
}

fn handle(request: Request, m: &mut Model, shell: &'static Shell) -> Response {
    match request {
        Request::Snapshot {
            disk_history,
            sensors,
        } => {
            if sensors {
                m.want_sensors_for_cli();
            }
            Response::Snapshot {
                snapshot: Box::new(snapshot(disk_history, m, shell)),
            }
        }
        Request::SetSetting { key, value } => set_setting(&key, &value, m),
        Request::ResetSettings => {
            m.update_settings(|s| *s = Settings::default());
            Response::done("Settings reset to their defaults")
        }
        Request::AwakeStart { mode } => awake_start(mode, m),
        Request::AwakeStop => {
            if !m.keep_awake.is_active() {
                return Response::done("No session was running");
            }
            m.stop_keep_awake();
            Response::done("Session ended; the Mac can sleep normally again")
        }
        Request::AwakeExtend { minutes } => awake_extend(minutes, m),
        Request::RunningApps => Response::Apps {
            apps: system::running_apps()
                .into_iter()
                .map(|a| ipc::RunningApp {
                    pid: a.pid,
                    name: a.name,
                })
                .collect(),
        },
        Request::FanActivate { active } => fan_activate(active, m),
        Request::FanSetControl { fan, control } => fan_set_control(fan, control, m),
        Request::FanSavePreset { name } => fan_presets(m, |f, fans| {
            if f.save_preset(fans, &name) {
                Ok(format!(
                    "Saved the current fan settings as \"{}\"",
                    name.trim()
                ))
            } else {
                Err(fans::FanSettings::preset_name_problem(&name))
            }
        }),
        Request::FanRenamePreset { from, to } => fan_presets(m, |f, _| {
            if f.preset(&from).is_none() {
                Err(format!("No preset called \"{from}\""))
            } else if f.rename_preset(&from, &to) {
                Ok(format!("Renamed \"{from}\" to \"{}\"", to.trim()))
            } else {
                Err(fans::FanSettings::preset_name_problem(&to))
            }
        }),
        Request::FanDeletePreset { name } => fan_presets(m, |f, _| {
            if f.preset(&name).is_none() {
                return Err(format!("No preset called \"{name}\""));
            }
            f.delete_preset(&name);
            Ok(format!("Deleted \"{name}\""))
        }),
        Request::DownloadAdd {
            urls,
            dir,
            name,
            preset,
            options,
        } => {
            let s = &m.download_settings;
            let own = match &preset {
                None if options.is_empty() => None,
                None => Some(s.options()),
                Some(p) => match s.find(p) {
                    Some(p) => Some(s.options_of(p)),
                    None => return Response::error(no_download_preset(p)),
                },
            };
            let own = own.map(|mut o| {
                for (opt, value) in options {
                    o.set(opt, value);
                }
                o
            });
            if dir.as_ref().is_some_and(|d| !d.is_absolute()) {
                return Response::error("The folder has to be a full path");
            }
            // All of them or none.
            let mut adds = Vec::new();
            for url in &urls {
                match names::parse_url(url) {
                    Ok(url) => adds.push(Add {
                        url,
                        name: name.clone().filter(|_| urls.len() == 1),
                        dir: dir.clone(),
                        options: own,
                    }),
                    Err(e) => return Response::error(format!("{url}: {e}")),
                }
            }
            match m.add_downloads(adds).as_slice() {
                [] => Response::error("Nothing to download"),
                [id] => Response::done(format!("Download {id} added")),
                ids => Response::done(format!(
                    "{} downloads added ({} to {})",
                    ids.len(),
                    ids[0],
                    ids[ids.len() - 1]
                )),
            }
        }
        Request::DownloadPause { id } => download_change(
            m,
            id,
            |s| s.is_active(),
            |s, id| {
                s.pause(id);
                "Paused"
            },
        ),
        Request::DownloadResume { id } => {
            let one = id.is_some();
            let can = move |s: State| s == State::Paused || (one && s == State::Failed);
            download_change(m, id, can, |s, id| {
                s.resume(id);
                "Resumed"
            })
        }
        Request::DownloadRemove { id } => download_change(
            m,
            Some(id),
            |_| true,
            |s, _| {
                s.remove(id);
                "Removed"
            },
        ),
        Request::DownloadClear => {
            let n = m.downloads().count(State::Done);
            m.with_downloads(|s| s.clear_done());
            Response::done(match n {
                0 => "No finished downloads to clear".into(),
                1 => "Cleared 1 finished download".into(),
                n => format!("Cleared {n} finished downloads"),
            })
        }
        Request::DownloadPreset { name } => download_settings(m, |s| {
            if s.choose(&name) {
                Ok(format!("Downloads: {}", s.preset))
            } else {
                Err(no_download_preset(&name))
            }
        }),
        Request::DownloadSet { option, value } => download_settings(m, |s| {
            s.set(option, value);
            let value = option.show(s.options().get(option));
            Ok(format!(
                "{}: {value} (on top of {})",
                option.label(),
                s.preset
            ))
        }),
        Request::DownloadReset => download_settings(m, |s| {
            s.reset();
            Ok(format!("{} is back to how it was made", s.preset))
        }),
        Request::DownloadSavePreset { name } => download_settings(m, |s| {
            if s.save_preset(&name) {
                Ok(format!("Saved the current options as \"{}\"", s.preset))
            } else {
                Err(DownloadSettings::preset_name_problem(&name))
            }
        }),
        Request::DownloadDeletePreset { name } => download_settings(m, |s| {
            if DownloadSettings::is_built_in(name.trim()) {
                Err(format!(
                    "\"{}\" is built in and can't be deleted",
                    name.trim()
                ))
            } else if s.delete_preset(&name) {
                Ok(format!("Deleted \"{}\"", name.trim()))
            } else {
                Err(no_download_preset(&name))
            }
        }),
        Request::DownloadFolder { dir } => {
            if let Some(d) = &dir
                && !(d.is_absolute() && d.is_dir())
            {
                return Response::error(format!("{} isn't a folder", d.display()));
            }
            download_settings(m, |s| {
                s.dir = dir;
                Ok(format!("Files go to {}", s.folder().display()))
            })
        }
        Request::SpeedTestStart => {
            if !speedtest::is_available() {
                return Response::error("The speed test needs macOS 12 or later");
            }
            let message = if matches!(m.speed_test, SpeedTest::Running { .. }) {
                "A speed test is already running"
            } else {
                m.start_speed_test();
                "Speed test started"
            };
            Response::SpeedTest {
                run: m.speed_test_run,
                message: message.into(),
            }
        }
        Request::SpeedTestCancel => {
            if !matches!(m.speed_test, SpeedTest::Running { .. }) {
                return Response::done("No speed test was running");
            }
            m.cancel_speed_test();
            Response::done("Speed test cancelled")
        }
        Request::SpeedTestCopy => match &m.speed_test {
            SpeedTest::Done { result, .. } => {
                let summary = crate::speed_test_summary(result);
                shell.copy(summary.clone());
                Response::done(format!("Copied: {summary}"))
            }
            _ => Response::error("There's no speed test result to copy yet"),
        },
        Request::HealthFix { id } => match m.health.iter().find(|c| c.id == id).map(|c| c.fix) {
            None => Response::error(format!("No health check with the id \"{id}\"")),
            Some(None) => Response::error(format!("The \"{id}\" check has no fix to run")),
            Some(Some(fix)) => {
                crate::run_health_fix(fix);
                Response::done("Done")
            }
        },
        Request::RunHealth => {
            m.run_health();
            Response::done("Running the health checks")
        }
        Request::DismissProblem { id } => {
            match m.problems.iter().find(|p| p.id == id) {
                None => return Response::error(format!("No problem with the id \"{id}\"")),
                Some(p) if !p.dismissable => {
                    return Response::error(format!(
                        "\"{}\" clears by itself once it's fixed",
                        p.title
                    ));
                }
                Some(_) => {}
            }
            m.clear_problem(&id);
            Response::done("Dismissed")
        }
        Request::SnoozeAlert { tag } => {
            let Some(kind) = utilify_core::alerts::AlertKind::from_tag(&tag) else {
                return Response::error(format!("No notification called \"{tag}\""));
            };
            m.alerts.snooze(kind, Instant::now());
            Response::done("Snoozed for an hour")
        }
        Request::SetLaunchAtLogin { on } => {
            let Some(now) = system::login::enabled() else {
                return Response::error("Launch at login needs macOS 13 and the bundled app");
            };
            if now != on {
                crate::toggle_launch_at_login(m);
            }
            match system::login::enabled() {
                Some(state) if state == on => Response::done(if on {
                    "Utilify will open at login"
                } else {
                    "Utilify won't open at login"
                }),
                _ => Response::error(
                    "macOS didn't take the change. Check System Settings › General › Login Items.",
                ),
            }
        }
        Request::OpenDashboard { tab } => {
            match tab.as_deref() {
                Some(name) => match Panel::parse(name) {
                    Some(panel) => shell.open(Some(panel)),
                    None => return Response::error(format!("No panel called \"{name}\"")),
                },
                None => shell.open(None),
            }
            Response::ok()
        }
        Request::OpenWorkbench => match workbench::open() {
            Ok(()) => Response::ok(),
            Err(e) => Response::error(e),
        },
        Request::Quit => {
            // Answer first, then quit through the normal path (fans back to
            // automatic, the session's last stretch saved).
            let _ = std::thread::Builder::new()
                .name("quit".into())
                .spawn(move || {
                    std::thread::sleep(Duration::from_millis(150));
                    shell.quit();
                });
            Response::done("Quitting Utilify")
        }
    }
}

fn set_setting(key: &str, value: &str, m: &mut Model) -> Response {
    let readings = &m.fans.sensors;
    let known = |id: &str| {
        id == sensors::CPU_AVERAGE_ID
            // Not read yet: take it, as the setting falls back by itself.
            || readings.is_empty()
            || sensors::find(readings, id).is_some()
    };
    let mut new = m.settings.clone();
    match new.set_field(key, value, known) {
        Ok(stored) => {
            let field = utilify_core::settings::find_field(key).map_or(key, |f| f.key);
            let message = format!("{field} = {stored}");
            m.update_settings(move |s| *s = new);
            Response::done(message)
        }
        Err(e) => Response::error(e),
    }
}

fn awake_start(mode: AwakeMode, m: &mut Model) -> Response {
    let mut subject = None;
    match mode {
        AwakeMode::For { minutes } if minutes == 0 || minutes > FOR_MAX_MINS => {
            return Response::error(format!(
                "A session lasts 1 minute to {} hours",
                FOR_MAX_MINS / 60
            ));
        }
        AwakeMode::WhileApp { pid } => {
            match system::running_apps().into_iter().find(|a| a.pid == pid) {
                Some(app) => subject = Some(app.name),
                None => {
                    return Response::error(format!(
                        "No running app with pid {pid} (`utilifyctl awake apps` lists them)"
                    ));
                }
            }
        }
        _ => {}
    }
    m.start_keep_awake(mode.to_mode(), Activation::Manual, subject);
    let status = m.keep_awake.status(Instant::now()).unwrap_or_default();
    Response::done(format!("Keeping the Mac awake: {status}"))
}

fn awake_extend(minutes: u32, m: &mut Model) -> Response {
    let now = Instant::now();
    let left = match m.keep_awake.session() {
        None => return Response::error("No session is running"),
        Some(s) => match s.remaining(now) {
            Some(left) => left,
            None => {
                return Response::error(format!(
                    "Only timed sessions can be extended; this one runs {}",
                    s.status(now).to_lowercase()
                ));
            }
        },
    };
    // Whole seconds, so 1:29:59.6 left plus 15 minutes reads 1:45:00.
    let more = Duration::from_secs(left.as_secs_f64().ceil() as u64 + minutes as u64 * 60);
    if more > Duration::from_secs(FOR_MAX_MINS as u64 * 60) {
        return Response::error(format!(
            "A session can't run longer than {} hours",
            FOR_MAX_MINS / 60
        ));
    }
    // As the notification's Add 30 Minutes does.
    m.start_keep_awake(Mode::For(more), Activation::Manual, None);
    Response::done(format!(
        "Session extended: {} left",
        utilify_core::format::countdown(more.as_secs())
    ))
}

/// Why changing the fans isn't possible now, as the deck's banner says.
fn fans_unavailable(m: &Model) -> Option<String> {
    let (_, detail) = helper_state(&m.fans.helper);
    (!m.fans.helper.is_ready()).then(|| format!("Can't set the fans: {detail}"))
}

fn fan_activate(active: Active, m: &mut Model) -> Response {
    // Automatic is always allowed, as in the deck and the menu: it's how to
    // clear manual control the helper can no longer apply.
    if active != Active::Automatic
        && let Some(why) = fans_unavailable(m)
    {
        return Response::error(why);
    }
    if let Active::Preset(name) = &active
        && m.fan_settings.preset(name).is_none()
    {
        return Response::error(format!("No preset called \"{name}\""));
    }
    let label = active.label().to_string();
    m.update_fan_settings(move |s, _| s.active = active);
    Response::done(format!("Fans: {label}"))
}

fn fan_set_control(index: u8, control: Control, m: &mut Model) -> Response {
    if let Some(why) = fans_unavailable(m) {
        return Response::error(why);
    }
    let Some(fan) = m.fans.fans.iter().find(|f| f.info.index == index) else {
        return Response::error(format!("No fan {index} (`utilifyctl fans` lists them)"));
    };
    let info = fan.info;
    let name = fan.name.clone();
    let control = match control {
        Control::Auto => Control::Auto,
        Control::Constant(rpm) if rpm.is_finite() => {
            Control::Constant(rpm.clamp(info.min, info.max))
        }
        Control::Constant(_) => return Response::error("That isn't a speed"),
        Control::SensorCurve {
            sensor_id,
            from_c,
            to_c,
        } => {
            if m.fans.sensors.is_empty() {
                return Response::error("The sensors haven't been read yet; try again in a moment");
            }
            if sensors::find(&m.fans.sensors, &sensor_id).is_none() {
                return Response::error(format!(
                    "No sensor called \"{sensor_id}\" (`utilifyctl sensors` lists them)"
                ));
            }
            if !CURVE_C.contains(&from_c) || !CURVE_C.contains(&to_c) || from_c >= to_c {
                return Response::error(format!(
                    "A curve runs between {:.0} and {:.0}°C, from a lower temperature to a higher one",
                    CURVE_C.start(),
                    CURVE_C.end()
                ));
            }
            Control::SensorCurve {
                sensor_id,
                from_c,
                to_c,
            }
        }
    };
    let label = control.describe(|id| sensors::find(&m.fans.sensors, id).map(|x| x.name.clone()));
    m.update_fan_settings(move |s, fans| s.set_control(fans, index, control));
    let active = m.fan_settings.active.label().to_string();
    Response::done(format!("{name}: {label} (fans: {active})"))
}

/// Edit the presets as the deck's editor does.
fn fan_presets(
    m: &mut Model,
    edit: impl FnOnce(&mut fans::FanSettings, &[utilify_smc::FanInfo]) -> Result<String, String>,
) -> Response {
    let mut f = m.fan_settings.clone();
    match edit(&mut f, &m.fan_infos()) {
        Ok(message) => {
            m.update_fan_settings(|settings, _| *settings = f);
            Response::done(message)
        }
        Err(e) => Response::error(e),
    }
}

fn no_download_preset(name: &str) -> String {
    format!("No preset called \"{name}\" (`utilifyctl downloads presets` lists them)")
}

/// Edit the download options as the deck does.
fn download_settings(
    m: &mut Model,
    edit: impl FnOnce(&mut DownloadSettings) -> Result<String, String>,
) -> Response {
    let mut s = m.download_settings.clone();
    match edit(&mut s) {
        Ok(message) => {
            m.update_download_settings(|now| *now = s);
            Response::done(message)
        }
        Err(e) => Response::error(e),
    }
}

/// Do something to one download, or to all that `can` take it.
fn download_change(
    m: &Model,
    id: Option<u64>,
    can: impl Fn(State) -> bool,
    act: impl FnOnce(&DownloadService, Option<u64>) -> &'static str,
) -> Response {
    let list = m.downloads();
    let subject = match id {
        Some(id) => match list.get(id) {
            None => {
                return Response::error(format!(
                    "No download {id} (`utilifyctl downloads` lists them)"
                ));
            }
            Some(d) if !can(d.state) => {
                return Response::error(format!("\"{}\" is {}", d.name, d.state.label()));
            }
            Some(d) => format!("\"{}\"", d.name),
        },
        None => match list.list.iter().filter(|d| can(d.state)).count() {
            0 => return Response::done("There was nothing to do"),
            1 => "1 download".into(),
            n => format!("{n} downloads"),
        },
    };
    let mut done = "";
    m.with_downloads(|s| done = act(s, id));
    Response::done(format!("{done} {subject}"))
}

/// The helper's state as a code and in words.
fn helper_state(h: &HelperStatus) -> (&'static str, String) {
    match h {
        HelperStatus::Unknown => ("unknown", "checking the fan helper".into()),
        HelperStatus::Unsupported => (
            "unsupported",
            "fan control needs an Apple Silicon Mac; speeds are read-only here".into(),
        ),
        HelperStatus::NotInstalled => (
            "not_installed",
            format!(
                "the fan helper isn't installed; run {} from the Utilify source folder",
                fans::client::INSTALL_COMMAND
            ),
        ),
        HelperStatus::NotRunning => (
            "not_running",
            "the fan helper is installed but not running".into(),
        ),
        HelperStatus::PermissionDenied => (
            "permission_denied",
            "only admin users can set fan speeds".into(),
        ),
        HelperStatus::Ready => ("ready", "connected".into()),
        HelperStatus::Broken(e) => ("broken", e.clone()),
    }
}

fn snapshot(with_disk_history: bool, s: &Model, shell: &Shell) -> ipc::Snapshot {
    let dashboard_open = shell.is_open();
    let workbench_open = workbench::is_open();
    let now = Instant::now();
    let m = &s.monitor;
    let rates = m.rates();
    let (session_down, session_up) = m.session_totals();
    let network = ipc::Network {
        down: rates.down,
        up: rates.up,
        link: rates.link.as_ref().map(|l| ipc::LinkView {
            name: l.name.clone(),
            capacity_bps: l.capacity_bps,
        }),
        utilization: rates.utilization(),
        session_down,
        session_up,
        history: m.history().iter().map(|p| [p.down, p.up]).collect(),
        history_capacity: m.history().capacity(),
    };

    let disk = m.disk();
    let samples = s.disk_history.with_live(disk_history::unix_now(), disk);
    let change = match (samples.first(), samples.last()) {
        (Some(a), Some(b)) if samples.len() >= 2 && b.at > a.at => {
            Some((b.used as i64 - a.used as i64, b.at - a.at))
        }
        _ => None,
    };
    let storage = ipc::Storage {
        disk: disk.map(|d| ipc::DiskView {
            total: d.total,
            available: d.available,
            used: d.used(),
        }),
        level: disk.map(|d| {
            use utilify_core::settings::StorageLevel;
            match s.settings.storage_level(d.used_fraction()) {
                StorageLevel::Ok => "ok",
                StorageLevel::Warn => "warn",
                StorageLevel::Danger => "danger",
            }
            .into()
        }),
        history: if with_disk_history {
            samples
        } else {
            Vec::new()
        },
        change,
    };

    let speed_test = match &s.speed_test {
        SpeedTest::Idle => ipc::SpeedTestState::Idle,
        SpeedTest::Running { started } => ipc::SpeedTestState::Running {
            elapsed_secs: started.elapsed().as_secs_f64(),
        },
        SpeedTest::Done { result, finished } => ipc::SpeedTestState::Done {
            down_bps: result.down_bps,
            up_bps: result.up_bps,
            idle_latency_ms: result.idle_latency_ms,
            responsiveness_rpm: result.responsiveness_rpm,
            interface: result.interface.clone(),
            ago_secs: finished.elapsed().as_secs(),
            summary: crate::speed_test_summary(result),
        },
        SpeedTest::Failed(e) => ipc::SpeedTestState::Failed { error: e.clone() },
    };

    let k = &s.keep_awake;
    let awake = ipc::Awake {
        session: k.session().map(|session| ipc::AwakeSession {
            mode: AwakeMode::from_mode(session.mode),
            label: session.mode.label(),
            status: session.status(now),
            activation: session.activation.label().into(),
            subject: session.subject.clone(),
            elapsed_secs: now.saturating_duration_since(session.started).as_secs(),
            remaining_secs: session
                .remaining(now)
                .map(|d| d.as_secs_f64().ceil() as u64),
        }),
        total_secs: k.total().as_secs(),
    };

    let f = &s.fans;
    let readings = &f.sensors;
    let sensor_name = |id: &str| sensors::find(readings, id).map(|x| x.name.clone());
    let (helper, helper_detail) = helper_state(&f.helper);
    let fans_view = ipc::Fans {
        control_supported: fans::service::CONTROL_SUPPORTED,
        helper: helper.into(),
        helper_detail,
        ready: f.helper.is_ready(),
        error: f.error.clone(),
        foreign: f.foreign,
        overheat: f.overheat.as_ref().map(|o| ipc::OverheatView {
            sensor: o.sensor.clone(),
            celsius: o.celsius,
        }),
        taking_over: f.taking_over,
        read_ago_secs: f.read_at.map(|t| t.elapsed().as_secs_f64()),
        active: s.fan_settings.active.clone(),
        active_label: s.fan_settings.active.label().into(),
        presets: s.fan_settings.presets.clone(),
        fans: f
            .fans
            .iter()
            .map(|fan| ipc::FanView {
                index: fan.info.index,
                name: fan.name.clone(),
                rpm: fan.info.current,
                min: fan.info.min,
                max: fan.info.max,
                manual: fan.info.manual,
                control: fan.control.clone(),
                control_label: fan.control.describe(sensor_name),
                target: fan.target,
                issue: fan.issue.clone(),
            })
            .collect(),
        sensors: readings
            .iter()
            .map(|x| ipc::SensorView {
                id: x.id.clone(),
                name: x.name.clone(),
                group: x.group.label().into(),
                celsius: x.celsius,
            })
            .collect(),
        cpu_average: sensors::cpu_average(readings),
    };

    let list = s.downloads();
    let ds = &s.download_settings;
    let downloads = ipc::Downloads {
        preset: ds.preset.clone(),
        options: ds.options(),
        changed: Opt::ALL.into_iter().filter(|o| ds.is_changed(*o)).collect(),
        presets: ds
            .names()
            .map(|name| ipc::DownloadPresetView {
                name: name.into(),
                built_in: DownloadSettings::is_built_in(name),
                options: ds.options_of(name),
                changed: ds.changed(name),
            })
            .collect(),
        folder: ds.folder(),
        rate: list.rate(),
        list: list.list.iter().map(Into::into).collect(),
    };

    ipc::Snapshot {
        app_version: env!("CARGO_PKG_VERSION").into(),
        network,
        storage,
        speed_test,
        speed_test_run: s.speed_test_run,
        awake,
        fans: fans_view,
        downloads,
        power: s.power.into(),
        thermal: format!("{:?}", s.thermal).to_lowercase(),
        problems: s
            .problems
            .iter()
            .map(|p| ipc::ProblemView {
                id: p.id.into(),
                status: p.status.into(),
                title: p.title.clone(),
                detail: p.detail.clone(),
                dismissable: p.dismissable,
            })
            .collect(),
        health: ipc::HealthReport {
            checks: s
                .health
                .iter()
                .map(|c| ipc::CheckView {
                    id: c.id.into(),
                    name: c.name.clone(),
                    status: c.status.into(),
                    detail: c.detail.clone(),
                    fix: c.fix.map(str::to_string),
                })
                .collect(),
            ago_secs: s.health_at.map(|t| t.elapsed().as_secs()),
            running: s.health_running(),
        },
        settings: s.settings.clone(),
        launch_at_login: system::login::enabled_cached(),
        dashboard_open,
        workbench_open,
        workbench_available: workbench::is_available(),
    }
}
