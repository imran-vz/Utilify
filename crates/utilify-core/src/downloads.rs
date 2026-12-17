//! Downloads over several connections at once, the way aria2c does them:
//! a file is cut into pieces, each piece comes over its own connection, and
//! a connection that runs out of work takes over half of the slowest one's.
//!
//! This module holds the options, the presets and what the rest of the app
//! sees of a download. [`service`] runs the transfers on a thread of its
//! own, [`plan`] divides files into pieces and reads the servers' answers,
//! and [`names`] picks file names that are safe to write.

pub mod names;
pub mod plan;
pub mod service;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One knob of the downloader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Opt {
    /// Connections one file may use at once.
    Connections,
    /// Pieces aren't cut smaller than this, in MB.
    MinSplit,
    /// Files that download at the same time; the rest wait in line.
    Files,
    /// The most one file may take, in KB/s. 0 is no limit.
    Limit,
    /// Attempts in a row that may fail before the download does.
    Tries,
    /// Seconds without a byte before a connection is started over.
    Timeout,
}

impl Opt {
    pub const ALL: [Opt; 6] = [
        Opt::Connections,
        Opt::MinSplit,
        Opt::Files,
        Opt::Limit,
        Opt::Tries,
        Opt::Timeout,
    ];

    /// Its name in `utilifyctl`.
    pub fn key(self) -> &'static str {
        match self {
            Opt::Connections => "connections",
            Opt::MinSplit => "min-split",
            Opt::Files => "files",
            Opt::Limit => "limit",
            Opt::Tries => "tries",
            Opt::Timeout => "timeout",
        }
    }

    pub fn parse_key(key: &str) -> Option<Opt> {
        let key = key.trim().replace('_', "-").to_ascii_lowercase();
        Opt::ALL.into_iter().find(|o| o.key() == key)
    }

    pub fn label(self) -> &'static str {
        match self {
            Opt::Connections => "Connections per file",
            Opt::MinSplit => "Smallest piece",
            Opt::Files => "Files at once",
            Opt::Limit => "Speed limit per file",
            Opt::Tries => "Tries",
            Opt::Timeout => "Timeout",
        }
    }

    /// The values the steppers go through, lowest first. Anything between
    /// the first and the last can be typed into `utilifyctl`.
    pub fn steps(self) -> &'static [u32] {
        match self {
            Opt::Connections => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16],
            Opt::MinSplit => &[1, 2, 5, 10, 20, 50, 100, 200, 500, 1000],
            Opt::Files => &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
            Opt::Limit => &[
                0, 100, 250, 500, 1_000, 2_000, 5_000, 10_000, 20_000, 50_000, 100_000,
            ],
            Opt::Tries => &[1, 2, 3, 5, 10, 20, 50],
            Opt::Timeout => &[10, 20, 30, 60, 120, 300],
        }
    }

    pub fn min(self) -> u32 {
        self.steps()[0]
    }

    pub fn max(self) -> u32 {
        self.steps()[self.steps().len() - 1]
    }

    /// The next value up or down from `value`, or `None` at the end.
    pub fn step(self, value: u32, up: bool) -> Option<u32> {
        let steps = self.steps();
        if up {
            steps.iter().copied().find(|&s| s > value)
        } else {
            steps.iter().rev().copied().find(|&s| s < value)
        }
    }

    /// `value` in words: `10 MB`, `no limit`, `2 min`.
    pub fn show(self, value: u32) -> String {
        match self {
            Opt::Connections | Opt::Files | Opt::Tries => value.to_string(),
            Opt::MinSplit if value >= 1000 && value.is_multiple_of(1000) => {
                format!("{} GB", value / 1000)
            }
            Opt::MinSplit => format!("{value} MB"),
            Opt::Limit if value == 0 => "none".into(),
            Opt::Limit if value >= 1000 => format!("{} MB/s", f64::from(value) / 1000.0),
            Opt::Limit => format!("{value} KB/s"),
            Opt::Timeout if value >= 60 && value.is_multiple_of(60) => {
                format!("{} min", value / 60)
            }
            Opt::Timeout => format!("{value} s"),
        }
    }

    /// Reads what someone typed: `8`, `20M`, `2 MB/s`, `none`, `90s`, `2m`.
    pub fn parse(self, text: &str) -> Result<u32, String> {
        let t = text.trim().to_ascii_lowercase().replace(' ', "");
        let value = match self {
            Opt::Connections | Opt::Files | Opt::Tries => t.parse().ok(),
            // In MB.
            Opt::MinSplit => scaled(
                &t,
                &[("gb", 1000.0), ("g", 1000.0), ("mb", 1.0), ("m", 1.0)],
            ),
            // In KB/s.
            Opt::Limit if matches!(t.as_str(), "none" | "off" | "unlimited") => Some(0),
            Opt::Limit => scaled(
                t.trim_end_matches("/s"),
                &[("mb", 1000.0), ("m", 1000.0), ("kb", 1.0), ("k", 1.0)],
            ),
            Opt::Timeout => scaled(&t, &[("min", 60.0), ("m", 60.0), ("sec", 1.0), ("s", 1.0)]),
        };
        let ok = |v: &u32| {
            (self.min()..=self.max()).contains(v) && !(self == Opt::Limit && (1..100).contains(v))
        };
        value.filter(ok).ok_or_else(|| match self {
            Opt::Limit => format!(
                "{} takes none, or {} to {}",
                self.key(),
                self.show(100),
                self.show(self.max())
            ),
            _ => format!(
                "{} takes {} to {}",
                self.key(),
                self.show(self.min()),
                self.show(self.max())
            ),
        })
    }

    /// `value` held to what the option accepts.
    fn hold(self, value: u32) -> u32 {
        match self {
            Opt::Limit if value == 0 => 0,
            Opt::Limit => value.clamp(100, self.max()),
            _ => value.clamp(self.min(), self.max()),
        }
    }
}

/// A number with one of `units` after it, or none.
fn scaled(text: &str, units: &[(&str, f64)]) -> Option<u32> {
    let (number, scale) = units
        .iter()
        .find_map(|(u, s)| text.strip_suffix(u).map(|n| (n, *s)))
        .unwrap_or((text, 1.0));
    let v = number.parse::<f64>().ok()? * scale;
    (v.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&v)).then(|| v.round() as u32)
}

/// A value for every [`Opt`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Options {
    pub connections: u32,
    pub min_split: u32,
    pub files: u32,
    pub limit: u32,
    pub tries: u32,
    pub timeout: u32,
}

impl Default for Options {
    fn default() -> Self {
        BUILT_IN[0].1
    }
}

impl Options {
    const fn new(
        connections: u32,
        min_split: u32,
        files: u32,
        limit: u32,
        tries: u32,
        timeout: u32,
    ) -> Self {
        Self {
            connections,
            min_split,
            files,
            limit,
            tries,
            timeout,
        }
    }

    pub fn get(&self, opt: Opt) -> u32 {
        match opt {
            Opt::Connections => self.connections,
            Opt::MinSplit => self.min_split,
            Opt::Files => self.files,
            Opt::Limit => self.limit,
            Opt::Tries => self.tries,
            Opt::Timeout => self.timeout,
        }
    }

    /// Sets one, held to its range.
    pub fn set(&mut self, opt: Opt, value: u32) {
        let value = opt.hold(value);
        *match opt {
            Opt::Connections => &mut self.connections,
            Opt::MinSplit => &mut self.min_split,
            Opt::Files => &mut self.files,
            Opt::Limit => &mut self.limit,
            Opt::Tries => &mut self.tries,
            Opt::Timeout => &mut self.timeout,
        } = value;
    }

    fn sanitized(mut self) -> Self {
        for opt in Opt::ALL {
            self.set(opt, self.get(opt));
        }
        self
    }
}

/// The presets that come with the app. The first is the default.
pub const BUILT_IN: [(&str, Options); 4] = [
    ("Balanced", Options::new(6, 10, 3, 0, 5, 60)),
    // Everything the line and the server will give.
    ("Fastest", Options::new(16, 1, 5, 0, 5, 30)),
    // In the background, leaving room for a call.
    ("Gentle", Options::new(2, 20, 1, 2_000, 10, 60)),
    // Trains and hotels: short waits, many tries.
    ("Patchy", Options::new(4, 2, 2, 0, 20, 20)),
];

/// A preset the user saved.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub options: Options,
}

pub const MAX_PRESET_NAME: usize = 40;

/// What `downloads.json` holds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadSettings {
    /// The preset in use, by name.
    pub preset: String,
    /// What was changed on top of each preset, by its name. A preset keeps
    /// its changes while another one is in use.
    pub changes: BTreeMap<String, BTreeMap<Opt, u32>>,
    pub presets: Vec<Preset>,
    /// Where files go; the Downloads folder if not set.
    pub dir: Option<PathBuf>,
}

impl Default for DownloadSettings {
    fn default() -> Self {
        Self {
            preset: BUILT_IN[0].0.into(),
            changes: BTreeMap::new(),
            presets: Vec::new(),
            dir: None,
        }
    }
}

impl DownloadSettings {
    /// Every preset's name, the built-in ones first.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        BUILT_IN
            .iter()
            .map(|(n, _)| *n)
            .chain(self.presets.iter().map(|p| p.name.as_str()))
    }

    /// `name` as it's spelled in the list, whatever the case it's typed in.
    pub fn find(&self, name: &str) -> Option<&str> {
        let name = name.trim();
        self.names()
            .find(|n| *n == name)
            .or_else(|| self.names().find(|n| n.eq_ignore_ascii_case(name)))
    }

    pub fn is_built_in(name: &str) -> bool {
        BUILT_IN.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    /// A preset as it was made, without the changes on top.
    pub fn original(&self, name: &str) -> Options {
        BUILT_IN
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, o)| *o)
            .or_else(|| {
                self.presets
                    .iter()
                    .find(|p| p.name == name)
                    .map(|p| p.options)
            })
            .unwrap_or_default()
    }

    /// A preset with its changes.
    pub fn options_of(&self, name: &str) -> Options {
        let mut o = self.original(name);
        for (opt, value) in self.changes.get(name).into_iter().flatten() {
            o.set(*opt, *value);
        }
        o
    }

    /// The options in force.
    pub fn options(&self) -> Options {
        self.options_of(&self.preset)
    }

    /// How many options of preset `name` were changed.
    pub fn changed(&self, name: &str) -> usize {
        self.changes.get(name).map_or(0, BTreeMap::len)
    }

    /// Whether the preset in use has `opt` changed.
    pub fn is_changed(&self, opt: Opt) -> bool {
        self.changes
            .get(&self.preset)
            .is_some_and(|c| c.contains_key(&opt))
    }

    /// Uses a preset. False if there's none by that name.
    pub fn choose(&mut self, name: &str) -> bool {
        let Some(name) = self.find(name).map(str::to_string) else {
            return false;
        };
        self.preset = name;
        true
    }

    /// Changes one option on top of the preset in use. Setting the preset's
    /// own value takes the change back.
    pub fn set(&mut self, opt: Opt, value: u32) {
        let value = opt.hold(value);
        let original = self.original(&self.preset).get(opt);
        let changes = self.changes.entry(self.preset.clone()).or_default();
        if value == original {
            changes.remove(&opt);
        } else {
            changes.insert(opt, value);
        }
        if changes.is_empty() {
            self.changes.remove(&self.preset);
        }
    }

    /// Puts the preset in use back to how it was made.
    pub fn reset(&mut self) {
        self.changes.remove(&self.preset);
    }

    /// Why [`DownloadSettings::save_preset`] turned `name` down, in words.
    pub fn preset_name_problem(name: &str) -> String {
        match name.trim() {
            "" => "Type a name first".into(),
            name => format!("\"{name}\" is built in. Pick another name"),
        }
    }

    /// Saves the options in force as a preset called `name`, replacing one
    /// of that name, and uses it. The changes move into it, so the preset
    /// they were made on is as it was again. False for an empty name or a
    /// built-in one.
    pub fn save_preset(&mut self, name: &str) -> bool {
        let Some(name) = preset_name(name) else {
            return false;
        };
        let options = self.options();
        self.changes.remove(&self.preset);
        // "night" replaces "Night" rather than sitting next to it.
        let name = match self.find(&name).map(str::to_string) {
            Some(found) => {
                self.changes.remove(&found);
                for p in self.presets.iter_mut().filter(|p| p.name == found) {
                    p.options = options;
                }
                found
            }
            None => {
                self.presets.push(Preset {
                    name: name.clone(),
                    options,
                });
                name
            }
        };
        self.preset = name;
        true
    }

    /// Deletes a saved preset. If it was in use, the default takes over.
    /// False if there's no saved preset by that name.
    pub fn delete_preset(&mut self, name: &str) -> bool {
        let Some(pos) = self
            .presets
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(name.trim()))
        else {
            return false;
        };
        let gone = self.presets.remove(pos).name;
        self.changes.remove(&gone);
        if self.preset == gone {
            self.preset = BUILT_IN[0].0.into();
        }
        true
    }

    /// Where files go.
    pub fn folder(&self) -> PathBuf {
        self.dir
            .clone()
            .or_else(crate::awake::downloads_dir)
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Fixes what a hand edit could break.
    fn sanitize(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.presets.retain(|p| {
            preset_name(&p.name).as_deref() == Some(p.name.as_str())
                && seen.insert(p.name.to_ascii_lowercase())
        });
        for p in &mut self.presets {
            p.options = p.options.sanitized();
        }
        match self.find(&self.preset).map(str::to_string) {
            Some(name) => self.preset = name,
            None => self.preset = BUILT_IN[0].0.into(),
        }
        for (name, mut changes) in std::mem::take(&mut self.changes) {
            if !self.names().any(|n| n == name) {
                continue;
            }
            let original = self.original(&name);
            changes.retain(|opt, v| {
                *v = opt.hold(*v);
                *v != original.get(*opt)
            });
            if !changes.is_empty() {
                self.changes.insert(name, changes);
            }
        }
        if self.dir.as_ref().is_some_and(|d| !d.is_absolute()) {
            self.dir = None;
        }
    }
}

/// `name` trimmed and shortened, unless it's empty or a built-in's.
fn preset_name(name: &str) -> Option<String> {
    let name: String = name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_PRESET_NAME)
        .collect();
    let name = name.trim_end().to_string();
    (!name.is_empty() && !DownloadSettings::is_built_in(&name)).then_some(name)
}

fn data_file(name: &str) -> Option<PathBuf> {
    Some(dirs::data_dir()?.join(crate::APP_IDENTIFIER).join(name))
}

pub fn default_path() -> Option<PathBuf> {
    data_file("downloads.json")
}

/// Where the list of downloads is kept between launches.
pub fn default_queue_path() -> Option<PathBuf> {
    data_file("download-queue.json")
}

/// Load the options; a missing or unreadable file gives the defaults. One
/// that doesn't parse is moved aside first ([`crate::quarantine`]).
pub fn load(path: &Path) -> DownloadSettings {
    let mut s: DownloadSettings = crate::load_json(path, "download settings").unwrap_or_default();
    s.sanitize();
    s
}

/// Save atomically.
pub fn save(path: &Path, settings: &DownloadSettings) -> std::io::Result<()> {
    crate::write_atomic(path, &serde_json::to_vec_pretty(settings)?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// Waiting for a place.
    Queued,
    Running,
    Paused,
    Done,
    Failed,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Queued => "waiting",
            State::Running => "running",
            State::Paused => "paused",
            State::Done => "done",
            State::Failed => "failed",
        }
    }

    /// Still has something to fetch, now or when it's its turn.
    pub fn is_active(self) -> bool {
        matches!(self, State::Queued | State::Running)
    }
}

/// One download, as the app shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub id: u64,
    pub url: String,
    pub name: String,
    pub dir: PathBuf,
    pub state: State,
    /// `None` until the server says, or if it never does.
    pub size: Option<u64>,
    pub done: u64,
    /// Bytes per second, over the last few seconds.
    pub rate: f64,
    /// Connections open now.
    pub connections: u32,
    /// The parts of the file that are in, as (start, end), in order.
    pub pieces: Vec<(u64, u64)>,
    /// Where each open connection is writing.
    pub heads: Vec<u64>,
    /// Why it failed.
    pub error: Option<String>,
    /// Worth knowing while it runs: a retry, a server that only allows one
    /// connection.
    pub note: Option<String>,
    /// When it was added and when it finished, in seconds since 1970.
    pub added: u64,
    pub finished: Option<u64>,
}

impl Download {
    /// 0..=1, or `None` while the size isn't known.
    pub fn fraction(&self) -> Option<f64> {
        match (self.state, self.size) {
            (State::Done, _) => Some(1.0),
            (_, Some(0)) => Some(1.0),
            (_, Some(size)) => Some((self.done as f64 / size as f64).clamp(0.0, 1.0)),
            (_, None) => None,
        }
    }

    /// Seconds to go at the present rate.
    pub fn eta_secs(&self) -> Option<u64> {
        let left = self.size?.saturating_sub(self.done);
        (self.state == State::Running && self.rate >= 1.0)
            .then(|| (left as f64 / self.rate).ceil() as u64)
    }

    /// The file as `n` equal cells, each with how much of it is in (0..=1).
    pub fn cells(&self, n: usize) -> Vec<f32> {
        let mut cells = vec![0.0f32; n];
        if self.state == State::Done {
            cells.fill(1.0);
            return cells;
        }
        let Some(size) = self.size.filter(|s| *s > 0) else {
            return cells;
        };
        let per = size as f64 / n as f64;
        for &(start, end) in &self.pieces {
            let (a, b) = (start as f64 / per, end.min(size) as f64 / per);
            let last = (b.ceil() as usize).min(n);
            for (i, cell) in cells.iter_mut().enumerate().take(last).skip(a as usize) {
                let i = i as f64;
                *cell += (b.min(i + 1.0) - a.max(i)).max(0.0) as f32;
            }
        }
        for c in &mut cells {
            *c = c.clamp(0.0, 1.0);
        }
        cells
    }

    /// The finished file.
    pub fn path(&self) -> PathBuf {
        self.dir.join(&self.name)
    }

    /// `example.com`.
    pub fn host(&self) -> &str {
        names::host(&self.url)
    }
}

/// Every download, those still to finish first in the order they were
/// added, then the rest, newest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub list: Vec<Download>,
    /// The list couldn't be written to disk.
    pub save_error: Option<String>,
}

impl Snapshot {
    pub fn get(&self, id: u64) -> Option<&Download> {
        self.list.iter().find(|d| d.id == id)
    }

    pub fn count(&self, state: State) -> usize {
        self.list.iter().filter(|d| d.state == state).count()
    }

    /// Running or waiting for a place.
    pub fn active(&self) -> usize {
        self.list.iter().filter(|d| d.state.is_active()).count()
    }

    /// All of them together, in bytes per second.
    pub fn rate(&self) -> f64 {
        self.list.iter().map(|d| d.rate).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_option_steps_and_parses() {
        for opt in Opt::ALL {
            assert!(opt.steps().windows(2).all(|w| w[0] < w[1]), "{opt:?}");
            assert_eq!(Opt::parse_key(opt.key()), Some(opt));
            assert_eq!(opt.step(opt.min(), false), None);
            assert_eq!(opt.step(opt.max(), true), None);
            for &v in opt.steps() {
                assert_eq!(opt.parse(&opt.show(v)), Ok(v), "{opt:?} {v}");
            }
            // Every built-in value is one the steppers land on.
            for (name, o) in BUILT_IN {
                assert!(opt.steps().contains(&o.get(opt)), "{name} {opt:?}");
            }
        }
        // Between two steps: to the neighbours, not past them.
        assert_eq!(Opt::MinSplit.step(15, true), Some(20));
        assert_eq!(Opt::MinSplit.step(15, false), Some(10));
        assert_eq!(Opt::parse_key("MIN_SPLIT"), Some(Opt::MinSplit));
    }

    #[test]
    fn typed_values() {
        assert_eq!(Opt::Limit.parse("2.5 MB/s"), Ok(2500));
        assert_eq!(Opt::Limit.parse("750"), Ok(750));
        assert_eq!(Opt::Limit.parse("off"), Ok(0));
        assert!(Opt::Limit.parse("50").is_err(), "too slow to mean it");
        assert!(Opt::Limit.parse("-1").is_err());
        assert_eq!(Opt::MinSplit.parse("1G"), Ok(1000));
        assert_eq!(Opt::Timeout.parse("2m"), Ok(120));
        assert!(Opt::Connections.parse("17").is_err());
        assert!(Opt::Connections.parse("1e99").is_err());
        assert!(Opt::MinSplit.parse("nan").is_err());
        assert_eq!(
            Opt::Connections.parse("0").unwrap_err(),
            "connections takes 1 to 16"
        );
    }

    #[test]
    fn changes_sit_on_top_of_their_preset() {
        let mut s = DownloadSettings::default();
        assert_eq!(s.options(), BUILT_IN[0].1);
        s.set(Opt::Connections, 9);
        s.set(Opt::Limit, 500);
        assert!(s.is_changed(Opt::Connections) && !s.is_changed(Opt::Tries));
        assert_eq!((s.options().connections, s.changed("Balanced")), (9, 2));
        // Back to the preset's value: not a change any more.
        s.set(Opt::Limit, 0);
        assert_eq!(s.changed("Balanced"), 1);

        // Another preset doesn't take them along, and they're still there
        // after.
        assert!(s.choose("fastest"));
        assert_eq!(s.options(), BUILT_IN[1].1);
        assert!(s.choose("Balanced"));
        assert_eq!(s.options().connections, 9);
        s.reset();
        assert_eq!(s.options(), BUILT_IN[0].1);
        assert!(s.changes.is_empty());
        assert!(!s.choose("nope"));
        s.set(Opt::Connections, 400);
        assert_eq!(s.options().connections, 16);
    }

    #[test]
    fn presets_are_saved_replaced_and_deleted() {
        let mut s = DownloadSettings::default();
        assert!(!s.save_preset("  ") && !s.save_preset("fastest"));
        s.set(Opt::Connections, 12);
        assert!(s.save_preset(" Night "));
        assert_eq!(s.preset, "Night");
        assert_eq!(s.options().connections, 12);
        assert_eq!(s.changed("Balanced"), 0, "the change moved");

        // A change on it, saved under the same name, updates it in place.
        s.set(Opt::Files, 8);
        assert_eq!(s.changed("Night"), 1);
        assert!(s.save_preset("night"));
        assert_eq!(s.presets.len(), 1);
        assert_eq!((s.options().files, s.changed("Night")), (8, 0));

        assert!(!s.delete_preset("Balanced"));
        assert!(s.delete_preset("Night"));
        assert_eq!(s.preset, "Balanced");
    }

    #[test]
    fn settings_round_trip_and_survive_hand_edits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("downloads.json");
        assert_eq!(load(&path), DownloadSettings::default());
        let mut s = DownloadSettings::default();
        s.set(Opt::Limit, 2000);
        s.save_preset("Night");
        s.set(Opt::Tries, 50);
        s.dir = Some("/tmp/x".into());
        save(&path, &s).unwrap();
        assert_eq!(load(&path), s);

        std::fs::write(
            &path,
            r#"{"preset": "Gone", "dir": "relative",
                "changes": {"Balanced": {"connections": 999, "tries": 5}, "Gone": {"tries": 1}},
                "presets": [{"name": "A", "options": {"connections": 0}},
                            {"name": "a", "options": {}}, {"name": "gentle", "options": {}}]}"#,
        )
        .unwrap();
        let s = load(&path);
        assert_eq!((s.preset.as_str(), s.dir.clone()), ("Balanced", None));
        assert_eq!(s.presets.len(), 1);
        assert_eq!(s.presets[0].options.connections, 1);
        assert_eq!(s.options().connections, 16);
        assert_eq!((s.changed("Balanced"), s.changes.len()), (1, 1));
    }

    fn download() -> Download {
        Download {
            id: 1,
            url: "https://example.com/a.bin".into(),
            name: "a.bin".into(),
            dir: "/tmp".into(),
            state: State::Running,
            size: Some(100),
            done: 35,
            rate: 10.0,
            connections: 2,
            pieces: vec![(0, 25), (50, 60)],
            heads: vec![25, 60],
            error: None,
            note: None,
            added: 0,
            finished: None,
        }
    }

    #[test]
    fn progress_in_numbers_and_cells() {
        let mut d = download();
        assert_eq!(d.fraction(), Some(0.35));
        assert_eq!(d.eta_secs(), Some(7));
        assert_eq!(d.cells(4), [1.0, 0.0, 0.4, 0.0]);
        assert_eq!(d.cells(2), [0.5, 0.2]);
        assert_eq!(d.host(), "example.com");
        d.size = None;
        assert_eq!((d.fraction(), d.eta_secs()), (None, None));
        assert_eq!(d.cells(2), [0.0, 0.0]);
        d.state = State::Done;
        assert_eq!(d.cells(2), [1.0, 1.0]);
        d.state = State::Running;
        d.size = Some(0);
        assert_eq!(d.fraction(), Some(1.0));
        assert_eq!(d.cells(2), [0.0, 0.0]);
    }
}
