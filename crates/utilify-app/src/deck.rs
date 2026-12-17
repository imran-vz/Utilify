//! The deck: the window that drops from the status item.
//!
//! It has no tabs. At rest it is a grid of five live instruments (network,
//! downloads, thermal and fans, storage, keep awake) over a line of system
//! state.
//! Pressing an instrument zooms it: it grows in place to fill the deck with
//! everything it can do, and the others shrink into a rail down the left
//! that stays live and takes a press to hop. Escape steps back out, and
//! closes the deck from the grid.
//!
//! Everything is drawn in one ink: charts, gauges and fill levels are
//! one-bit dither patterns ([`draw`]), the look of the menu-bar strip
//! grown large.
//!
//! What it costs: nothing while closed (no timers, no threads, and the
//! engine sends no snapshots). While open, most snapshots don't run the
//! view at all. What moves every second (the network graph, the rates, a
//! fan's speed, a temperature) is drawn into shared pictures and live text
//! the elements are bound to, so it shows at the next frame on its own
//! ([`Deck::set_snapshot`]). The view runs only when the shape of what is
//! shown changes, and then rebuilds only the instruments whose shape
//! changed ([`rune::memo`] keyed on digests of what each one shows, worked
//! out once per snapshot, the slow-moving parts only when they change).

mod awake;
mod downloads;
mod draw;
mod kit;
mod logic;
mod network;
mod scenes;
mod storage;
mod system;
#[cfg(test)]
mod tests;
mod theme;
mod thermal;

use crate::engine::{Engine, Model, Snapshot};
use draw::{Fx, Plates, Texts};
use rune::{
    App, AppSpec, Cx, Effect, El, Key, KeyEvent, Spring, SpringPair, TextEdit, Transition, Tx, el,
    memo, row, text,
};
use std::fmt::{Debug, Write as _};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use theme::{Ink, ty};
use utilify_core::downloads::DownloadSettings;
use utilify_core::fans::FanSettings;
use utilify_core::settings::Settings;

/// The deck's size in points, and its corner radius.
pub const SIZE: (f32, f32) = (720.0, 480.0);
pub const CORNER: f32 = 14.0;

/// Room around the modules and between them.
const PAD: f32 = 12.0;
const GAP: f32 = 8.0;
/// The rail's width while an instrument is zoomed.
const RAIL_W: f32 = 124.0;
/// Where the zoomed instrument (or the system panel) sits.
const MAIN: [f32; 4] = [
    PAD + RAIL_W + GAP,
    PAD,
    SIZE.0 - 2.0 * PAD - RAIL_W - GAP,
    SIZE.1 - 2.0 * PAD,
];
/// The zoom: quick, no bounce.
const ZOOM: Spring = Spring::new(0.26, 0.0);

/// How an instrument's contents change size with the zoom: the old
/// contents are gone within the first third of the move and the new ones
/// come in over its second half, so the two never show on top of each
/// other while the box travels.
fn swap() -> Transition {
    let gone = Effect {
        opacity: 0.0,
        opacity_window: (0.65, 1.0),
        ..Effect::IDENTITY
    };
    let coming = Effect {
        opacity: 0.0,
        opacity_window: (0.5, 1.0),
        ..Effect::IDENTITY
    };
    Transition {
        insertion: coming,
        removal: gone,
        ..Transition::opacity()
    }
    .springs(SpringPair::new(ZOOM, Spring::new(0.2, 0.0)))
}
/// How long a toast stays up; one with an Undo stays longer.
const TOAST_FOR: Duration = Duration::from_secs(3);
const UNDO_FOR: Duration = Duration::from_secs(6);
/// A second press within this long confirms Reset.
const CONFIRM_FOR: Duration = Duration::from_secs(4);

/// The parts of the deck something outside it can ask for: the menu, a
/// notification, `utilifyctl open <panel>`. `Overview` is the grid; the
/// rest are an instrument zoomed (`Fans` is thermal and fans) or the system
/// panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Panel {
    #[default]
    Overview,
    Network,
    Storage,
    Awake,
    Fans,
    Downloads,
    Settings,
}

impl Panel {
    pub const ALL: [Panel; 7] = [
        Panel::Overview,
        Panel::Network,
        Panel::Storage,
        Panel::Awake,
        Panel::Fans,
        Panel::Downloads,
        Panel::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Panel::Overview => "overview",
            Panel::Network => "network",
            Panel::Storage => "storage",
            Panel::Awake => "awake",
            Panel::Fans => "fans",
            Panel::Downloads => "downloads",
            Panel::Settings => "settings",
        }
    }

    pub fn parse(name: &str) -> Option<Panel> {
        let name = name.trim().to_lowercase();
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The order next and previous walk them in: the grid, the instruments
    /// as the rail lists them, then the system panel.
    const WALK: [Panel; 7] = [
        Panel::Overview,
        Panel::Network,
        Panel::Fans,
        Panel::Storage,
        Panel::Awake,
        Panel::Downloads,
        Panel::Settings,
    ];

    fn step(self, forward: bool) -> Panel {
        let i = Self::WALK.iter().position(|p| *p == self).unwrap_or(0);
        Self::WALK[logic::wrap(i, Self::WALK.len(), forward)]
    }

    /// The panel a key asks for: 0 the grid, 1 to 4 and D the instruments,
    /// 5 the system panel.
    fn for_key(c: char) -> Option<Panel> {
        Some(match c {
            '0' => Panel::Overview,
            '5' => Panel::Settings,
            c => Inst::ALL
                .into_iter()
                .find(|i| i.cap() == c.to_ascii_uppercase())?
                .panel(),
        })
    }
}

/// The five instruments, in the order the rail lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Inst {
    Network,
    Thermal,
    Storage,
    Awake,
    Downloads,
}

impl Inst {
    const ALL: [Inst; 5] = [
        Inst::Network,
        Inst::Thermal,
        Inst::Storage,
        Inst::Awake,
        Inst::Downloads,
    ];

    fn panel(self) -> Panel {
        match self {
            Inst::Network => Panel::Network,
            Inst::Thermal => Panel::Fans,
            Inst::Storage => Panel::Storage,
            Inst::Awake => Panel::Awake,
            Inst::Downloads => Panel::Downloads,
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|i| *i == self).unwrap_or(0)
    }

    /// The key that opens it, as drawn on its cap.
    fn cap(self) -> char {
        match self {
            Inst::Network => '1',
            Inst::Thermal => '2',
            Inst::Storage => '3',
            Inst::Awake => '4',
            Inst::Downloads => 'D',
        }
    }

    fn key(self) -> &'static str {
        match self {
            Inst::Network => "network",
            Inst::Thermal => "thermal",
            Inst::Storage => "storage",
            Inst::Awake => "awake",
            Inst::Downloads => "downloads",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Inst::Network => "Network",
            Inst::Thermal => "Thermal and fans",
            Inst::Storage => "Storage",
            Inst::Awake => "Keep awake",
            Inst::Downloads => "Downloads",
        }
    }

    /// Where it sits on the grid: `[x, y, w, h]`.
    fn home(self) -> [f32; 4] {
        match self {
            Inst::Network => [12.0, 12.0, 444.0, 188.0],
            Inst::Downloads => [12.0, 208.0, 444.0, 68.0],
            Inst::Thermal => [464.0, 12.0, 244.0, 208.0],
            Inst::Storage => [12.0, 284.0, 444.0, 148.0],
            Inst::Awake => [464.0, 228.0, 244.0, 204.0],
        }
    }

    /// Its slot in the rail, under the way back to the grid. Downloads has
    /// the least to say and gets the low one.
    fn slot(self) -> [f32; 4] {
        let h = if self == Inst::Downloads { 40.0 } else { 78.0 };
        [PAD, 48.0 + self.index() as f32 * 86.0, RAIL_W, h]
    }

    /// Where it sits, and how much of itself it shows, while the deck is
    /// on `panel`.
    fn place(self, panel: Panel) -> ([f32; 4], Size) {
        if panel == Panel::Overview {
            (self.home(), Size::Tile)
        } else if panel == self.panel() {
            (MAIN, Size::Full)
        } else {
            (self.slot(), Size::Mini)
        }
    }
}

/// How much of itself an instrument shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Size {
    /// On the grid: the reading and its picture, one or two quick controls.
    Tile,
    /// In the rail: one number and a small picture.
    Mini,
    /// Zoomed: everything.
    Full,
}

/// What a toast's Undo puts back.
#[derive(Clone, Debug)]
pub(crate) enum Undo {
    Settings(Box<Settings>),
    Fans(Box<FanSettings>),
    Downloads(Box<DownloadSettings>),
    /// The download with this id, taken off the list.
    Download(u64),
}

/// A short confirmation along the deck's bottom edge.
#[derive(Clone, Debug)]
pub(crate) struct Toast {
    text: String,
    undo: Option<Undo>,
    /// On the window's clock.
    until: f64,
}

/// What the deck remembers that isn't the engine's: half-made choices and
/// what the pointer is over.
#[derive(Default)]
pub(crate) struct Ui {
    /// The custom keep-awake length and end time, once changed.
    for_mins: Option<u32>,
    until: Option<u16>,
    /// The apps a session can follow, read when the deck opens, and the
    /// one picked.
    apps: Vec<crate::system::RunningApp>,
    app: usize,
    /// The preset name being typed, the preset being renamed, and a note
    /// under the field.
    preset_name: TextEdit,
    renaming: Option<String>,
    preset_hint: Option<String>,
    /// The link being typed and what's wrong with it, and the same for the
    /// name of a download preset.
    link: TextEdit,
    link_hint: Option<String>,
    download_preset: TextEdit,
    download_hint: Option<String>,
    /// The storage history sample under the pointer.
    storage_hover: Option<usize>,
    /// Reset was pressed once; a second press before this confirms it.
    reset_until: Option<f64>,
    toast: Option<Toast>,
}

impl Ui {
    /// Everything here an instrument's view reads, for its memo.
    fn hash(&self, h: &mut impl Hasher) {
        (self.for_mins, self.until, self.app).hash(h);
        for a in &self.apps {
            (a.pid, &a.name).hash(h);
        }
        for e in [&self.preset_name, &self.link, &self.download_preset] {
            (&e.text, e.anchor, e.focus, e.focused).hash(h);
        }
        (&self.link_hint, &self.download_hint).hash(h);
        (&self.renaming, &self.preset_hint, self.storage_hover).hash(h);
        self.reset_until.is_some().hash(h);
    }
}

/// Digests of the parts of a snapshot that change now and then: worked out
/// when they change, not on every snapshot.
#[derive(Clone, Copy, Default)]
pub(crate) struct Digest {
    pub settings: u64,
    /// Disk usage and its stored history.
    pub disk: u64,
    pub fan_settings: u64,
    /// The download options and presets, not the list.
    pub downloads: u64,
    pub speed_test: u64,
    /// Power, thermal state, the health checks, problems, login, workbench.
    pub system: u64,
}

fn digest(value: &impl Debug) -> u64 {
    let mut h = Fx::default();
    hash_debug(&mut h, value);
    h.finish()
}

fn system_parts(s: &Snapshot) -> impl Debug + PartialEq + '_ {
    (
        s.power,
        s.thermal,
        &s.health,
        s.health_running,
        &s.problems,
        s.login,
        s.workbench_available,
    )
}

impl Digest {
    fn of(s: &Snapshot) -> Digest {
        Digest {
            settings: digest(&s.settings),
            disk: digest(&(&s.disk, &s.disk_history)),
            fan_settings: digest(&s.fan_settings),
            downloads: digest(&s.download_settings),
            speed_test: digest(&s.speed_test),
            system: digest(&system_parts(s)),
        }
    }

    /// Bring the digests from `old` up to `new`. Formatting a part for its
    /// digest waits for the part to change. The storage history is shared
    /// between snapshots until a sample lands, so it is rarely compared.
    fn refresh(&mut self, old: &Snapshot, new: &Snapshot) {
        if old.settings != new.settings {
            self.settings = digest(&new.settings);
        }
        if old.disk != new.disk
            || !(Arc::ptr_eq(&old.disk_history, &new.disk_history)
                || old.disk_history == new.disk_history)
        {
            self.disk = digest(&(&new.disk, &new.disk_history));
        }
        if old.fan_settings != new.fan_settings {
            self.fan_settings = digest(&new.fan_settings);
        }
        if old.download_settings != new.download_settings {
            self.downloads = digest(&new.download_settings);
        }
        if old.speed_test != new.speed_test {
            self.speed_test = digest(&new.speed_test);
        }
        if system_parts(old) != system_parts(new) {
            self.system = digest(&system_parts(new));
        }
    }
}

pub struct Deck {
    /// `None` in headless runs, where there's no engine.
    pub engine: Option<Engine>,
    /// What the instruments show. Until the engine's first snapshot this
    /// is an empty one, so each shows its own "nothing yet".
    pub snap: Arc<Snapshot>,
    pub panel: Panel,
    pub(crate) plates: Plates,
    pub(crate) texts: Texts,
    pub(crate) ui: Ui,
    pub(crate) digest: Digest,
    /// [`Deck::shape`] when the view last had to run for a snapshot.
    shape: u64,
}

impl Deck {
    fn new(engine: Option<Engine>) -> Deck {
        let snap = Arc::new(scenes::blank());
        Deck {
            engine,
            digest: Digest::of(&snap),
            snap,
            panel: Panel::default(),
            plates: Plates::default(),
            texts: Texts::default(),
            ui: Ui::default(),
            shape: 0,
        }
    }

    /// Each instrument as the deck shows it now: where, and at what size.
    /// The zoomed one shows twice, the second time in its rail slot.
    fn shown(&self) -> impl Iterator<Item = (Inst, Size, [f32; 4])> + '_ {
        let here = Inst::ALL
            .into_iter()
            .find(|i| i.panel() == self.panel)
            .map(|i| (i, Size::Mini, i.slot()));
        Inst::ALL
            .into_iter()
            .map(|i| {
                let (rect, size) = i.place(self.panel);
                (i, size, rect)
            })
            .chain(here)
    }

    /// Everything the view builds from, apart from what is drawn live: when
    /// this is unchanged a snapshot needs no view run.
    fn shape(&self) -> u64 {
        let mut h = Fx::default();
        self.panel.hash(&mut h);
        for (inst, size, _) in self.shown() {
            version_core(self, inst, size).hash(&mut h);
        }
        chrome_version(self).hash(&mut h);
        self.ui.hash(&mut h);
        self.ui.toast.as_ref().map(|t| &t.text).hash(&mut h);
        h.finish()
    }

    /// Draw what moves with every reading into the pictures and text the
    /// shown elements are bound to.
    fn live(&self) {
        for (inst, size, [_, _, w, h]) in self.shown() {
            match inst {
                Inst::Network => network::live(self, size, w, h),
                Inst::Thermal => thermal::live(self, size, w, h),
                Inst::Downloads => downloads::live(self, size, w, h),
                Inst::Storage | Inst::Awake => {}
            }
        }
    }

    /// Show `panel` (the deck may be closed; it opens on it).
    pub fn show(&mut self, panel: Panel) {
        if self.panel != panel {
            self.panel = panel;
            self.ui.storage_hover = None;
            self.ui.reset_until = None;
        }
        self.want_sensors();
    }

    /// Every sensor is read only while the zoomed thermal instrument lists
    /// them; the rest of the deck shows one temperature.
    fn want_sensors(&self) {
        if let Some(engine) = &self.engine {
            engine.show_sensor_list(self.panel == Panel::Fans);
        }
    }

    /// The deck is about to appear.
    pub fn opened(&mut self) {
        self.want_sensors();
        // Not in headless runs: these ask the system.
        if self.engine.is_some() {
            crate::system::login::refresh();
            self.ui.apps = crate::system::running_apps();
            self.ui.app = self.ui.app.min(self.ui.apps.len().saturating_sub(1));
        }
    }

    /// A fresh snapshot from the engine (only sent while the deck is open).
    /// Draws what moves straight into the bound pictures and text, and
    /// returns whether the view has to run as well: only when the shape of
    /// what is shown changed (a link came up, a number grew a digit).
    pub fn set_snapshot(&mut self, snapshot: Arc<Snapshot>) -> bool {
        let old = std::mem::replace(&mut self.snap, snapshot);
        self.digest.refresh(&old, &self.snap);
        self.live();
        let shape = self.shape();
        std::mem::replace(&mut self.shape, shape) != shape
    }

    /// Change the model on the engine thread; the snapshot that results
    /// comes back by itself. Does nothing without an engine.
    pub(crate) fn run(&self, f: impl FnOnce(&mut Model) + Send + 'static) {
        if let Some(engine) = &self.engine {
            engine.run(f);
        }
    }

    /// Show a toast for a few seconds, replacing any showing.
    pub(crate) fn toast(&mut self, tx: &mut Tx, text: impl Into<String>, undo: Option<Undo>) {
        let stay = if undo.is_some() { UNDO_FOR } else { TOAST_FOR };
        self.ui.toast = Some(Toast {
            text: text.into(),
            undo,
            until: tx.clock() + stay.as_secs_f64(),
        });
        tx.wake_after(stay);
    }

    /// Seconds from `t` to the snapshot. The view reads time only through
    /// the snapshot, so the same snapshot always draws the same deck.
    pub(crate) fn secs_since(&self, t: std::time::Instant) -> u64 {
        self.snap.at.saturating_duration_since(t).as_secs()
    }
}

/// Feeds `{:?}` output straight into a hasher: a cheap way to key a memo
/// on a value that has no `Hash` (floats inside).
struct HashWriter<'a, H: Hasher>(&'a mut H);

impl<H: Hasher> std::fmt::Write for HashWriter<'_, H> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

pub(crate) fn hash_debug(h: &mut impl Hasher, value: &impl Debug) {
    let _ = write!(HashWriter(h), "{value:?}|");
}

/// What one instrument's elements depend on at one size, leaving out what
/// it draws live ([`Deck::live`]).
fn version_core(d: &Deck, inst: Inst, size: Size) -> u64 {
    let mut h = Fx::default();
    (inst, size, d.digest.settings).hash(&mut h);
    match inst {
        Inst::Network => network::version(d, size, &mut h),
        Inst::Thermal => thermal::version(d, size, &mut h),
        Inst::Storage => storage::version(d, &mut h),
        Inst::Awake => awake::version(d, &mut h),
        Inst::Downloads => downloads::version(d, size, &mut h),
    }
    if size == Size::Full {
        d.ui.hash(&mut h);
    }
    h.finish()
}

fn version(d: &Deck, inst: Inst, size: Size, k: &Ink) -> u64 {
    let mut h = Fx::default();
    (version_core(d, inst, size), k.dark).hash(&mut h);
    h.finish()
}

/// What the system line, the rail's system slot and the system panel
/// depend on.
fn chrome_version(d: &Deck) -> u64 {
    let mut h = Fx::default();
    (d.digest.settings, d.digest.system, d.panel).hash(&mut h);
    system::checked_when(d).hash(&mut h);
    d.ui.reset_until.is_some().hash(&mut h);
    h.finish()
}

fn view(d: &Deck, cx: &mut Cx<Deck>) -> El {
    let k = Ink::of(cx.system_dark());
    cx.foreground(k.ink);
    let mut root = el()
        .key("deck")
        .w_full()
        .h_full()
        .fill(k.ground)
        .motion(ZOOM)
        // ⌘V with no field focused.
        .on_paste(downloads::pasted);
    for inst in Inst::ALL {
        let ([x, y, w, h], size) = inst.place(d.panel);
        let body = body(d, &k, inst, size, w, h);
        let mut module = el()
            .key(inst.key())
            .absolute(x, y)
            .size(w, h)
            .radius(kit::R_MODULE)
            .fill(k.face)
            .border(1.0, k.line)
            .clip_rounded(kit::R_MODULE)
            .child(body);
        if size != Size::Full {
            module = module
                .role("button")
                .label(format!("{}: show everything", inst.title()))
                .hover_border(k.dim)
                .on_press(move |d: &mut Deck| d.show(inst.panel()));
        }
        root = root.child(module);
    }
    let chrome = (chrome_version(d), k.dark);
    if d.panel == Panel::Overview {
        root = root.child(memo("system-line", chrome, || system::line(d, &k)));
    } else {
        root = root
            .child(rail_home(&k))
            .child(memo("rail/system", chrome, || system::rail(d, &k)));
        // The zoomed instrument's slot in the rail, so the rail keeps its
        // shape and says where you are.
        if let Some(inst) = Inst::ALL.into_iter().find(|i| i.panel() == d.panel) {
            let [x, y, w, h] = inst.slot();
            root = root.child(
                el().key("rail/here")
                    .absolute(x, y)
                    .size(w, h)
                    .radius(kit::R_MODULE)
                    .fill(k.face)
                    .border(1.0, k.accent)
                    .clip_rounded(kit::R_MODULE)
                    .child(body(d, &k, inst, Size::Mini, w, h)),
            );
        }
    }
    if d.panel == Panel::Settings {
        root = root.child(memo("system", chrome, || system::panel(d, &k)));
    }
    if let Some(t) = &d.ui.toast {
        root = root.child(toast(&k, t));
    }
    root
}

/// One instrument at one size, rebuilt only when what it shows changed.
fn body(d: &Deck, k: &Ink, inst: Inst, size: Size, w: f32, h: f32) -> El {
    memo(
        format!("{}/{size:?}", inst.key()),
        version(d, inst, size, k),
        || {
            let body = match inst {
                Inst::Network => network::build(d, k, size, w, h),
                Inst::Thermal => thermal::build(d, k, size, w, h),
                Inst::Storage => storage::build(d, k, size, w, h),
                Inst::Awake => awake::build(d, k, size, w, h),
                Inst::Downloads => downloads::build(d, k, size, w, h),
            };
            el().key(format!("{}/{size:?}", inst.key()))
                .absolute(0.0, 0.0)
                .size(w, h)
                .transition(swap())
                .child(body)
        },
    )
}

/// The short name an instrument goes by in the rail.
pub(crate) fn rail_name(inst: Inst) -> &'static str {
    match inst {
        Inst::Network => "NETWORK",
        Inst::Thermal => "THERMAL",
        Inst::Storage => "STORAGE",
        Inst::Awake => "AWAKE",
        Inst::Downloads => "DOWNLOADS",
    }
}

/// The rail's way back to the grid.
fn rail_home(k: &Ink) -> El {
    row()
        .key("rail/home")
        .role("button")
        .label("Back to all instruments")
        .absolute(PAD, PAD)
        .size(RAIL_W, 28.0)
        .px(8.0)
        .center_y()
        .gap(6.0)
        .radius(kit::R_MODULE)
        .fill(k.face)
        .border(1.0, k.line)
        .hover_border(k.dim)
        .child(text("‹").font(ty::NUM_STRONG).color(k.ink))
        .child(text("ALL").font(ty::KEY).color(k.ink))
        .child(rune::spacer())
        .child(text("ESC").font(ty::HEAD).color(k.faint))
        .on_press(|d: &mut Deck| d.show(Panel::Overview))
}

/// The header of a zoomed module: its key and name, a line about it, and
/// the way back.
pub(crate) fn full_header(d: &Deck, k: &Ink, cap: char, name: &str, about: El) -> El {
    row()
        .w_full()
        .h(22.0)
        .center_y()
        .gap(12.0)
        .child(kit::tag(d, k, cap, name, 2.0, false))
        .child(el().grow(1.0).min_w(0.0).child(about))
        .child(kit::button(
            k,
            "close-panel",
            "Esc",
            false,
            Some(kit::act(|d, _| d.show(Panel::Overview))),
        ))
}

fn toast(k: &Ink, t: &Toast) -> El {
    let mut bar = row()
        .key("toast")
        .h(32.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(kit::R_CONTROL)
        .fill(k.ink)
        .child(text(t.text.clone()).font(ty::STRONG).color(k.ground));
    if t.undo.is_some() {
        bar = bar.child(
            el().key("toast/undo")
                .role("button")
                .label("Undo")
                .h(20.0)
                .px(7.0)
                .center()
                .radius(2.0)
                .border(1.0, k.ground)
                .child(text("UNDO").font(ty::KEY).color(k.ground))
                .on_press(|d: &mut Deck| {
                    let Some(Toast {
                        undo: Some(undo), ..
                    }) = d.ui.toast.take()
                    else {
                        return;
                    };
                    match undo {
                        Undo::Settings(before) => {
                            d.run(move |m| m.update_settings(|s| *s = *before))
                        }
                        Undo::Fans(before) => {
                            d.run(move |m| m.update_fan_settings(|s, _| *s = *before))
                        }
                        Undo::Downloads(before) => {
                            d.run(move |m| m.update_download_settings(|s| *s = *before))
                        }
                        Undo::Download(id) => d.run(move |m| m.with_downloads(|s| s.restore(id))),
                    }
                }),
        );
    }
    row()
        .key("toast-row")
        .pin(Some(0.0), None, Some(0.0), Some(18.0))
        .justify_center()
        .paint_order(10)
        .child(bar)
}

/// Put the deck away, as a click elsewhere does.
fn close() {
    if let Some(shell) = crate::shell() {
        shell.close();
    }
}

/// Keys the focused control left: Escape steps out, numbers and D jump.
fn on_key(d: &mut Deck, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let m = ev.mods;
    match &ev.key {
        Key::Escape => {
            if d.panel == Panel::Overview {
                close();
            } else {
                d.show(Panel::Overview);
            }
        }
        Key::Tab if m.ctrl => d.show(d.panel.step(!m.shift)),
        Key::Command('w') => close(),
        Key::Command('q') => tx.quit(),
        Key::Command('b') => crate::open_workbench(),
        Key::Command(',') => d.show(Panel::Settings),
        // Straight to typing a link.
        Key::Command('d') => downloads::ask_for_link(d, tx),
        Key::Command(']' | '}') => d.show(d.panel.step(true)),
        Key::Command('[' | '{') => d.show(d.panel.step(false)),
        Key::Command(c) => match Panel::for_key(*c) {
            Some(p) => d.show(p),
            None => return false,
        },
        Key::Text(t) if !(m.cmd || m.ctrl || m.alt) => {
            let mut chars = t.chars();
            match (chars.next().and_then(Panel::for_key), chars.next()) {
                (Some(p), None) => d.show(p),
                _ => return false,
            }
        }
        _ => return false,
    }
    true
}

/// Runs when a wake the deck asked for comes due: takes the toast down and
/// disarms Reset. The deck asks for no other wakes.
fn poll(d: &mut Deck, _now: f64, tx: &mut Tx) -> bool {
    let now = tx.clock();
    let mut changed = false;
    if d.ui.toast.as_ref().is_some_and(|t| now >= t.until) {
        d.ui.toast = None;
        changed = true;
    }
    if d.ui.reset_until.is_some_and(|t| now >= t) {
        d.ui.reset_until = None;
        changed = true;
    }
    changed
}

/// The deck as a Rune app. `engine` is `None` for headless runs.
pub fn app(engine: Option<Engine>) -> App<Deck> {
    let spec = AppSpec {
        fonts: &[
            include_bytes!("../../../assets/fonts/geist/Geist-Regular.ttf"),
            include_bytes!("../../../assets/fonts/geist/Geist-Medium.ttf"),
            include_bytes!("../../../assets/fonts/geist-mono/GeistMono-Regular.ttf"),
            include_bytes!("../../../assets/fonts/geist-mono/GeistMono-Medium.ttf"),
        ],
        families: ("Geist", "Geist Mono"),
        scenes: scenes::SCENES,
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new(utilify_core::PRODUCT_NAME, SIZE, || unreachable!(), view)
    };
    App::new(spec).init(move || Deck::new(engine))
}
