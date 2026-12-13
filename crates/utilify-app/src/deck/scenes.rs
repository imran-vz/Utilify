//! Made-up readings for headless runs (`--snap out.png --scene NAME`) and
//! tests, and the empty snapshot the deck shows before the engine's first.

use super::{Deck, Panel};
use crate::engine::{Problem, Snapshot, SpeedTest};
use crate::system::RunningApp;
use std::sync::Arc;
use std::time::{Duration, Instant};
use utilify_core::alerts::Thermal;
use utilify_core::awake::{Activation, Mode, Session};
use utilify_core::disk::DiskUsage;
use utilify_core::disk_history::{self, DiskHistory};
use utilify_core::fans::controller::{FanStatus, HelperStatus, Overheat};
use utilify_core::fans::service::FanSnapshot;
use utilify_core::fans::{Active, Control, FanSettings, Preset};
use utilify_core::health::{self, Check, Health};
use utilify_core::history::RatePoint;
use utilify_core::net::{Link, NetRates};
use utilify_core::power::PowerState;
use utilify_core::sensors::{self, Sensor, SensorGroup};
use utilify_core::settings::Settings;
use utilify_core::speedtest::SpeedTestResult;
use utilify_smc::FanInfo;

/// Nothing read yet: every instrument shows its own "waiting".
pub fn blank() -> Snapshot {
    Snapshot {
        at: Instant::now(),
        settings: Settings::default(),
        rates: NetRates::default(),
        history: Vec::new(),
        totals: (0, 0),
        disk: None,
        disk_history: Default::default(),
        speed_test: SpeedTest::Idle,
        thermal: Thermal::Nominal,
        awake: None,
        awake_status: None,
        awake_total: Duration::ZERO,
        fans: FanSnapshot::default(),
        fan_settings: FanSettings::default(),
        power: PowerState::default(),
        health: Vec::new(),
        health_at: None,
        health_running: false,
        problems: Vec::new(),
        login: None,
        workbench_available: false,
    }
}

const GB: u64 = 1_000_000_000;

/// A repeatable stand-in for noise, in 0..1.
fn noise(i: u64) -> f64 {
    let mut x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66D;
    x ^= x >> 31;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    (x % 10_000) as f64 / 10_000.0
}

/// Two minutes of traffic: a big download in bursts, a steady trickle up.
fn traffic() -> Vec<RatePoint> {
    (0..utilify_core::monitor::HISTORY_LEN as u64)
        .map(|i| {
            let t = i as f64;
            let burst = ((t / 9.0).sin() * 0.5 + 0.5).powf(1.6);
            let swell = (t / 37.0).cos() * 0.25 + 0.75;
            RatePoint {
                down: (0.4e6 + 11.0e6 * burst * swell) * (0.8 + 0.4 * noise(i)),
                up: (0.15e6 + 1.6e6 * ((t / 13.0).cos() * 0.5 + 0.5))
                    * (0.7 + 0.6 * noise(i + 999)),
            }
        })
        .collect()
}

fn disk(used_gb: u64) -> DiskUsage {
    DiskUsage {
        total: 494 * GB,
        available: (494 - used_gb) * GB,
    }
}

/// Three weeks of used space creeping up to `used_gb`, with a clear-out
/// part way.
fn disk_story(used_gb: u64) -> DiskHistory {
    let now = disk_history::unix_now();
    let mut h = DiskHistory::default();
    let steps = 84u64;
    for i in 0..steps {
        let back = (steps - i) * 6 * 3_600;
        let t = i as f64 / steps as f64;
        let cleared = if (0.45..0.5).contains(&t) { 6.0 } else { 0.0 };
        let gb = used_gb as f64 - 19.0 * (1.0 - t) - cleared + noise(i + 77) * 1.4;
        h.record(
            now - back,
            DiskUsage {
                total: 494 * GB,
                available: 494 * GB - (gb * GB as f64) as u64,
            },
        );
    }
    h
}

fn sensor(id: &str, name: &str, group: SensorGroup, celsius: f32) -> Sensor {
    Sensor {
        id: id.into(),
        name: name.into(),
        group,
        celsius,
    }
}

fn sensor_list() -> Vec<Sensor> {
    use SensorGroup::*;
    vec![
        sensor(sensors::CPU_AVERAGE_ID, "CPU Core Average", Cpu, 61.4),
        sensor("cpu-p1", "CPU Performance Core 1", Cpu, 64.2),
        sensor("cpu-p2", "CPU Performance Core 2", Cpu, 66.8),
        sensor("cpu-e1", "CPU Efficiency Core 1", Cpu, 52.1),
        sensor("gpu-1", "GPU Cluster 1", Gpu, 55.0),
        sensor("gpu-2", "GPU Cluster 2", Gpu, 54.3),
        sensor("soc-1", "Power Manager Die", Soc, 49.7),
        sensor("bat-1", "Battery Cell 1", Battery, 33.2),
        sensor("bat-2", "Battery Cell 2", Battery, 33.0),
        sensor("ssd-1", "SSD", Storage, 41.5),
        sensor("wifi", "Wi-Fi Module", Wireless, 44.0),
        sensor("amb", "Ambient", Ambient, 27.5),
    ]
}

fn fan(index: u8, name: &str, current: f32, control: Control, target: Option<f32>) -> FanStatus {
    FanStatus {
        info: FanInfo {
            index,
            current,
            min: 1_200.0,
            max: 5_800.0,
            target: target.unwrap_or(current),
            manual: target.is_some(),
        },
        name: name.into(),
        control,
        target,
        issue: None,
    }
}

fn checks() -> Vec<Check> {
    let ok = |id, name: &str, detail: &str| Check {
        id,
        name: name.into(),
        status: Health::Ok,
        detail: detail.into(),
        fix: None,
    };
    vec![
        ok("data-dir", "Settings folder", "Readable and writable"),
        ok("network", "Network counters", "Reading en0"),
        ok("disk", "Startup volume", "Reading /"),
        ok("speed-test", "Speed test", "networkQuality is installed"),
        ok("fans", "Fan helper", "Answering"),
    ]
}

/// A Mac in the middle of a working day: a download running, fans on
/// automatic, two thirds of the disk used.
fn busy() -> Snapshot {
    let now = Instant::now();
    let history = traffic();
    let last = history.last().copied().unwrap_or_default();
    Snapshot {
        rates: NetRates {
            down: last.down,
            up: last.up,
            down_bytes: last.down as u64,
            up_bytes: last.up as u64,
            link: Some(Link {
                name: "Wi-Fi (en0)".into(),
                capacity_bps: 866_000_000,
            }),
        },
        history,
        totals: (48 * GB + 300_000_000, 3 * GB + 120_000_000),
        disk: Some(disk(318)),
        disk_history: disk_story(318).into(),
        fans: FanSnapshot {
            fans: vec![
                fan(0, "Left fan", 2_140.0, Control::Auto, None),
                fan(1, "Right fan", 2_310.0, Control::Auto, None),
            ],
            sensors: sensor_list(),
            helper: HelperStatus::Ready,
            read_at: Some(now),
            ..FanSnapshot::default()
        },
        power: PowerState {
            on_battery: false,
            percent: Some(82),
            charging: true,
            minutes_to_empty: None,
            has_battery: true,
            low_power_mode: false,
        },
        awake_total: Duration::from_secs(3 * 3_600 + 20 * 60),
        health: checks(),
        health_at: now.checked_sub(Duration::from_secs(140)),
        login: Some(true),
        workbench_available: true,
        ..blank()
    }
}

fn show(d: &mut Deck, panel: Panel, snap: Snapshot) {
    d.snap = Arc::new(snap);
    d.panel = panel;
    d.ui.apps = ["Safari", "Xcode", "Final Cut Pro"]
        .iter()
        .enumerate()
        .map(|(i, name)| RunningApp {
            pid: 400 + i as i32,
            name: name.to_string(),
        })
        .collect();
}

fn tested() -> Snapshot {
    let mut s = busy();
    s.speed_test = SpeedTest::Done {
        result: SpeedTestResult {
            down_bps: 412_000_000,
            up_bps: 38_500_000,
            idle_latency_ms: Some(14.0),
            responsiveness_rpm: Some(940.0),
            interface: Some("en0".into()),
        },
        finished: s.at.checked_sub(Duration::from_secs(190)).unwrap_or(s.at),
    };
    s
}

/// Fans set by hand: one held, one on a curve, on battery.
fn manual() -> Snapshot {
    let mut s = busy();
    let curve = Control::SensorCurve {
        sensor_id: sensors::CPU_AVERAGE_ID.into(),
        from_c: 50.0,
        to_c: 85.0,
    };
    s.fans.fans = vec![
        fan(
            0,
            "Left fan",
            5_780.0,
            Control::Constant(5_800.0),
            Some(5_800.0),
        ),
        fan(1, "Right fan", 5_640.0, curve.clone(), Some(5_800.0)),
    ];
    s.fans.sensors[0].celsius = 88.6;
    s.fans.sensors[1].celsius = 91.3;
    s.fans.sensors[2].celsius = 93.0;
    s.thermal = Thermal::Serious;
    s.fan_settings = FanSettings {
        active: Active::Custom,
        custom: vec![Control::Constant(5_800.0), curve],
        presets: vec![
            Preset {
                name: "Rendering".into(),
                controls: vec![Control::Constant(4_800.0), Control::Constant(4_800.0)],
            },
            Preset {
                name: "Quiet evening".into(),
                controls: vec![Control::Constant(1_400.0), Control::Auto],
            },
        ],
    };
    s.power = PowerState {
        on_battery: true,
        percent: Some(41),
        charging: false,
        minutes_to_empty: Some(96),
        has_battery: true,
        low_power_mode: false,
    };
    s
}

fn holding() -> Snapshot {
    let mut s = busy();
    let started =
        s.at.checked_sub(Duration::from_secs(18 * 60))
            .unwrap_or(s.at);
    let session = Session::new(
        Mode::For(Duration::from_secs(3_600)),
        Activation::Manual,
        None,
        started,
        9 * 3_600,
    );
    s.awake_status = Some(session.status(s.at));
    s.awake = Some(session);
    s
}

fn troubled() -> Snapshot {
    let mut s = busy();
    s.problems = vec![Problem {
        id: "login-item",
        status: Health::Warn,
        title: "Couldn't turn launch at login on".into(),
        detail: "The request was refused. Check System Settings › General › Login Items, \
                 where Utilify may need to be allowed."
            .into(),
        dismissable: true,
    }];
    s.health[0] = Check {
        id: "data-dir",
        name: "Settings folder".into(),
        status: Health::Fail,
        detail: "Can't write to the folder, so changes won't be kept.".into(),
        fix: Some(health::FIX_REVEAL_DATA_DIR),
    };
    s.health[4] = Check {
        id: "fans",
        name: "Fan helper".into(),
        status: Health::Warn,
        detail: "Installed but not answering.".into(),
        fix: None,
    };
    s.login = Some(false);
    s
}

/// Several things wrong at once, to see the accent at work on the grid.
fn alarmed() -> Snapshot {
    let mut s = holding();
    s.rates = NetRates::default();
    s.disk = Some(disk(462));
    s.disk_history = disk_story(462).into();
    s.thermal = Thermal::Serious;
    s.fans.overheat = Some(Overheat {
        sensor: "CPU Performance Core 2".into(),
        celsius: 104.0,
    });
    s.fans.sensors[2].celsius = 104.0;
    s.fans.sensors[0].celsius = 97.2;
    s.problems = troubled().problems;
    s.power = PowerState {
        on_battery: true,
        percent: Some(12),
        charging: false,
        minutes_to_empty: Some(22),
        has_battery: true,
        low_power_mode: true,
    };
    s
}

pub const SCENES: &[(&str, fn(&mut Deck))] = &[
    ("home", |d| show(d, Panel::Overview, busy())),
    ("home-alarm", |d| show(d, Panel::Overview, alarmed())),
    ("first-launch", |d| d.panel = Panel::Overview),
    ("network", |d| show(d, Panel::Network, tested())),
    ("thermal", |d| show(d, Panel::Fans, busy())),
    ("fans-manual", |d| show(d, Panel::Fans, manual())),
    ("storage", |d| show(d, Panel::Storage, busy())),
    ("awake", |d| show(d, Panel::Awake, busy())),
    ("awake-running", |d| show(d, Panel::Awake, holding())),
    ("settings", |d| show(d, Panel::Settings, busy())),
    ("settings-problem", |d| show(d, Panel::Settings, troubled())),
    ("first-launch-thermal", |d| d.panel = Panel::Fans),
];

/// The scenes' snapshots, for tests.
#[cfg(test)]
pub fn busy_for_tests() -> Snapshot {
    busy()
}
