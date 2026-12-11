//! The deck: the window that drops from the status item.
//!
//! It has no tabs. At rest it is a grid of four live instruments (network,
//! thermal and fans, storage, keep awake) over a line of system state.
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
//! engine sends no snapshots). While open, a snapshot rebuilds only the
//! instruments whose own numbers changed ([`rune::memo`] keyed on what each
//! one shows), and a picture is redrawn only when its content changed.

mod awake;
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
use draw::Plates;
use rune::{App, AppSpec, Cx, El, Key, KeyEvent, Spring, TextEdit, Tx, el, memo, row, text};
use std::fmt::{Debug, Write as _};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use theme::{Ink, ty};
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
    Settings,
}

impl Panel {
    pub const ALL: [Panel; 6] = [
        Panel::Overview,
        Panel::Network,
        Panel::Storage,
        Panel::Awake,
        Panel::Fans,
        Panel::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Panel::Overview => "overview",
            Panel::Network => "network",
            Panel::Storage => "storage",
            Panel::Awake => "awake",
            Panel::Fans => "fans",
            Panel::Settings => "settings",
        }
    }

    pub fn parse(name: &str) -> Option<Panel> {
        let name = name.trim().to_lowercase();
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// The order the number keys and next/previous walk them in: the grid,
    /// the instruments as they sit on it, then the system panel.
    const WALK: [Panel; 6] = [
        Panel::Overview,
        Panel::Network,
        Panel::Fans,
        Panel::Storage,
        Panel::Awake,
        Panel::Settings,
    ];

    fn step(self, forward: bool) -> Panel {
        let i = Self::WALK.iter().position(|p| *p == self).unwrap_or(0);
        Self::WALK[logic::wrap(i, Self::WALK.len(), forward)]
    }

    /// The panel a number key asks for: 0 the grid, 1 to 4 the instruments,
    /// 5 the system panel.
    fn for_digit(c: char) -> Option<Panel> {
        Self::WALK.get(c.to_digit(10)? as usize).copied()
    }
}

/// The four instruments, in the order they sit on the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Inst {
    Network,
    Thermal,
    Storage,
    Awake,
}

impl Inst {
    const ALL: [Inst; 4] = [Inst::Network, Inst::Thermal, Inst::Storage, Inst::Awake];

    fn panel(self) -> Panel {
        match self {
            Inst::Network => Panel::Network,
            Inst::Thermal => Panel::Fans,
            Inst::Storage => Panel::Storage,
            Inst::Awake => Panel::Awake,
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|i| *i == self).unwrap_or(0)
    }

    /// Its number key.
    fn digit(self) -> char {
        (b'1' + self.index() as u8) as char
    }

    fn key(self) -> &'static str {
        match self {
            Inst::Network => "network",
            Inst::Thermal => "thermal",
            Inst::Storage => "storage",
            Inst::Awake => "awake",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Inst::Network => "Network",
            Inst::Thermal => "Thermal and fans",
            Inst::Storage => "Storage",
            Inst::Awake => "Keep awake",
        }
    }

    /// Where it sits on the grid: `[x, y, w, h]`.
    fn home(self) -> [f32; 4] {
        match self {
            Inst::Network => [12.0, 12.0, 444.0, 264.0],
            Inst::Thermal => [464.0, 12.0, 244.0, 208.0],
            Inst::Storage => [12.0, 284.0, 444.0, 148.0],
            Inst::Awake => [464.0, 228.0, 244.0, 204.0],
        }
    }

    /// Its slot in the rail.
    fn slot(self) -> [f32; 4] {
        [PAD, 48.0 + self.index() as f32 * 94.0, RAIL_W, 86.0]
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
        let e = &self.preset_name;
        (&e.text, e.anchor, e.focus, e.focused).hash(h);
        (&self.renaming, &self.preset_hint, self.storage_hover).hash(h);
        self.reset_until.is_some().hash(h);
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
    pub(crate) ui: Ui,
}

impl Deck {
    fn new(engine: Option<Engine>) -> Deck {
        Deck {
            engine,
            snap: Arc::new(scenes::blank()),
            panel: Panel::default(),
            plates: Plates::default(),
            ui: Ui::default(),
        }
    }

    /// Show `panel` (the deck may be closed; it opens on it).
    pub fn show(&mut self, panel: Panel) {
        if self.panel != panel {
            self.panel = panel;
            self.ui.storage_hover = None;
            self.ui.reset_until = None;
        }
    }

    /// The deck is about to appear.
    pub fn opened(&mut self) {
        // Not in headless runs: these ask the system.
        if self.engine.is_some() {
            crate::system::login::refresh();
            self.ui.apps = crate::system::running_apps();
            self.ui.app = self.ui.app.min(self.ui.apps.len().saturating_sub(1));
        }
    }

    /// A fresh snapshot from the engine (only sent while the deck is open).
    pub fn set_snapshot(&mut self, snapshot: Arc<Snapshot>) {
        self.snap = snapshot;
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

/// What one instrument's picture of itself depends on.
fn version(d: &Deck, inst: Inst, size: Size, k: &Ink) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (inst, size, k.dark).hash(&mut h);
    hash_debug(&mut h, &d.snap.settings);
    match inst {
        Inst::Network => network::version(d, &mut h),
        Inst::Thermal => thermal::version(d, &mut h),
        Inst::Storage => storage::version(d, &mut h),
        Inst::Awake => awake::version(d, &mut h),
    }
    if size == Size::Full {
        d.ui.hash(&mut h);
    }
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
        .motion(ZOOM);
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
    if d.panel == Panel::Overview {
        root = root.child(system::line(d, &k));
    } else {
        root = root
            .child(rail_home(&k))
            .child(system::rail(d, &k));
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
        root = root.child(system::panel(d, &k));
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
            };
            el().key(format!("{}/{size:?}", inst.key()))
                .absolute(0.0, 0.0)
                .size(w, h)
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
pub(crate) fn full_header(d: &Deck, k: &Ink, digit: char, name: &str, about: El) -> El {
    row()
        .w_full()
        .h(22.0)
        .center_y()
        .gap(12.0)
        .child(kit::tag(d, k, digit, name, 2.0, false))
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

/// Keys the focused control left: Escape steps out, numbers jump.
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
        Key::Command(']' | '}') => d.show(d.panel.step(true)),
        Key::Command('[' | '{') => d.show(d.panel.step(false)),
        Key::Command(c) => match Panel::for_digit(*c) {
            Some(p) => d.show(p),
            None => return false,
        },
        Key::Text(t) if !(m.cmd || m.ctrl || m.alt) => {
            let mut chars = t.chars();
            match (chars.next().and_then(Panel::for_digit), chars.next()) {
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
