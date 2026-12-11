//! The workbench's state and its wiring into Rune: what the window is, the
//! keys it hears, its menus and the scenes used for headless snapshots.

use crate::engine::Baker;
use crate::palette::Palette;
use crate::tex::Tex;
use crate::tools::inspect::Inspect;
use crate::tools::pipeline::Pipeline;
use crate::tools::{TOOLS, Tool};
use crate::{palette, shell, theme};
use rune::{AppHandle, AppSpec, Chrome, Cx, El, Key, KeyEvent, MenuItem, Shortcut, Tx};
use std::path::PathBuf;
use utilify_chef::session::{self, Session};

/// A short message for the user. Confirmations show briefly; problems stay
/// until dismissed or for a while.
pub struct Notice {
    pub text: String,
    pub problem: bool,
    /// Clock time it goes away; set by the first poll after it appears.
    pub until: Option<f64>,
}

pub struct App {
    /// This window, for work that finishes on another thread.
    pub me: Option<AppHandle<App>>,
    pub tex: Tex,
    /// Index into [`TOOLS`] of the tool showing.
    pub tool: usize,
    pub pipeline: Pipeline,
    pub inspect: Inspect,
    pub palette: Palette,
    pub notice: Option<Notice>,
}

impl App {
    /// `me` is `None` in tests and headless runs, where baking happens on
    /// the calling thread so a snapshot shows results.
    pub fn new(me: Option<AppHandle<App>>, session: Session, path: Option<PathBuf>) -> App {
        let baker = me.clone().map(|handle| {
            Baker::spawn(move |report| {
                handle.update_if(move |s: &mut App, _| s.pipeline.apply(report));
            })
        });
        let mut pipeline = Pipeline::new(session, path, baker);
        pipeline.recovered = session::take_recovered_files().into_iter().next();
        let mut app = App {
            me,
            tex: Tex::new(),
            tool: 0,
            pipeline,
            inspect: Inspect::default(),
            palette: Palette::default(),
            notice: None,
        };
        if let Some(moved) = app.pipeline.recovered.take() {
            app.warn(format!(
                "The saved workbench couldn't be read, so it starts empty. The old file was moved to {}",
                moved.display()
            ));
        }
        app
    }

    pub fn tool(&self) -> &'static Tool {
        &TOOLS[self.tool.min(TOOLS.len() - 1)]
    }

    /// Confirm something that worked.
    pub fn say(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            problem: false,
            until: None,
        });
    }

    /// Report something that didn't.
    pub fn warn(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            text: text.into(),
            problem: true,
            until: None,
        });
    }

    pub fn show_tool(&mut self, index: usize) {
        if index < TOOLS.len() {
            self.tool = index;
            self.palette.close();
        }
    }
}

/// Where the session is kept, next to the app's settings.
fn session_path() -> Option<PathBuf> {
    utilify_core::settings::default_path().map(|p| p.with_file_name("workbench.json"))
}

fn view(s: &App, cx: &mut Cx<App>) -> El {
    shell::view(s, cx)
}

/// Timers. Runs before each frame and after each handler, so everything
/// that wants a later wake asks for it here.
fn poll(s: &mut App, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(n) = &mut s.notice {
        match n.until {
            None => {
                let secs = if n.problem { 8.0 } else { 2.2 };
                n.until = Some(now + secs);
                tx.wake_after(std::time::Duration::from_secs_f64(secs));
            }
            Some(t) if now >= t => {
                s.notice = None;
                changed = true;
            }
            Some(_) => {}
        }
    }
    for tool in TOOLS {
        changed |= (tool.poll)(s, now, tx);
    }
    changed
}

/// Window-wide keys, heard before whatever has focus.
fn on_key(s: &mut App, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let cmd = ev.mods.cmd && !ev.mods.alt && !ev.mods.ctrl;
    match &ev.key {
        Key::Command('k') | Key::Command('f') if cmd => {
            palette::toggle(s, tx);
            true
        }
        Key::Command('o') if cmd => {
            open_file(s, tx);
            true
        }
        Key::Enter if cmd && !s.palette.open => {
            bake(s, tx);
            true
        }
        Key::Command(c @ '1'..='9') if cmd => {
            let i = *c as usize - '1' as usize;
            if i < TOOLS.len() {
                s.show_tool(i);
                tx.instant();
            }
            i < TOOLS.len()
        }
        _ => false,
    }
}

pub fn bake(s: &mut App, _: &mut Tx) {
    s.pipeline.bake_all();
}

/// Ask for a file and hand it to the tool showing.
pub fn open_file(s: &mut App, tx: &mut Tx) {
    s.palette.close();
    let options = rune::FileDialogOptions {
        title: "Open File".into(),
        ..Default::default()
    }
    .confirm_label("Use as Input");
    tx.open_file(options, |s: &mut App, result, tx| match result {
        Ok(Some(path)) => (s.tool().open)(s, &[path], tx),
        Ok(None) => {}
        Err(e) => s.warn(format!("Couldn't show the file dialog: {e}")),
    });
}

fn keys(chord: &str) -> Option<Shortcut> {
    chord.parse().ok()
}

fn item(menu: &str, title: &str, chord: &str, action: fn(&mut App, &mut Tx)) -> MenuItem<App> {
    let mut item = MenuItem::new(title, action).menu(menu);
    if let Some(k) = keys(chord) {
        // The window's own key handling takes the chord first (it is the
        // same action); the menu shows it.
        item = item.key_equivalent(k).keys_first();
    }
    item
}

/// The app, ready to run or to drive headless in tests.
pub fn build() -> rune::App<App> {
    let spec = AppSpec {
        min_size: Some((960.0, 600.0)),
        fonts: theme::FONTS,
        families: theme::FAMILIES,
        poll: Some(poll),
        scenes: crate::scenes::SCENES,
        ..AppSpec::new(
            "Utilify Workbench",
            (1360.0, 860.0),
            || App::new(None, Session::default(), None),
            view,
        )
    };
    let app = rune::App::new(spec);
    let handle = app.handle();
    app.init(move || {
        // Headless runs (snapshots, tests) start from a blank session and
        // bake inline; a real window loads the saved one and bakes on the
        // worker.
        if rune::is_headless() {
            App::new(None, Session::default(), None)
        } else {
            let path = session_path();
            let session = path.as_deref().map(session::load).unwrap_or_default();
            App::new(Some(handle), session, path)
        }
    })
    .chrome(Chrome {
        traffic_lights: Some((16.0, 17.0)),
        ..Chrome::DEFAULT
    })
    .centered()
    .on_key_capture(on_key)
    .on_open_files(|s, files, tx| (s.tool().open)(s, files, tx))
    .on_close(|s, _| s.pipeline.save_now())
    .on_quit(|s, _| s.pipeline.save_now())
    .on_rest(|s, _| {
        // Nothing has been drawn for a while: drop the laid-out rows.
        s.pipeline.viewer.release();
        s.inspect.viewer.release();
        false
    })
    .menu_item(item("File", "Open File…", "mod+o", open_file))
    .menu_item(item("Pipeline", "Bake", "mod+enter", bake))
    .menu_item(item("Pipeline", "Add Operation…", "mod+k", palette::toggle))
    .menu_item(MenuItem::new("Paste Recipe", crate::tools::pipeline::paste_recipe).menu("Pipeline"))
    .menu_item(MenuItem::new("Copy Recipe", crate::tools::pipeline::copy_recipe).menu("Pipeline"))
}
