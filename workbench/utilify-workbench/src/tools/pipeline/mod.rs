//! The Pipeline tool: input, a chain of operations, output. This module is
//! its state and everything that changes it; [`view`] draws it and [`args`]
//! draws a step's argument controls.
//!
//! Every step keeps its last output, so an edit re-bakes from the first
//! step it touches (see `engine`), off the UI thread and after a short
//! pause.

mod args;
mod view;

pub use view::{band, commands, copy_recipe, open_files, paste_recipe, poll, view};

use crate::engine::{self, Baker, Job, Outcome, Report, StageOut, Summary};
use crate::inspector::Viewer;
use crate::tex;
use rune::{Pixels, TextEdit};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use utilify_chef::session::{self, Session};
use utilify_chef::{ArgKind, ArgValue, Dish, Operation, Recipe, Step};

/// Pause after an edit before auto bake runs, so typing doesn't bake on
/// every keystroke.
const BAKE_DELAY: Duration = Duration::from_millis(120);
/// The session is written this long after the last change.
pub const SAVE_DELAY: Duration = Duration::from_secs(1);
/// A bake still running after this shows the busy light.
pub const BUSY_AFTER: Duration = Duration::from_millis(250);

/// Raw bytes used in place of typed input: an opened file, or binary output
/// moved to the input.
pub struct InputFile {
    pub name: String,
    pub bytes: Arc<Dish>,
}

/// The stage the inspector shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sel {
    Input,
    Step(u64),
    Output,
}

/// A step, the text fields editing its arguments, and its last result.
pub struct StepView {
    pub id: u64,
    pub step: Step,
    /// One per argument; `None` for arguments edited without a text field.
    pub fields: Vec<Option<TextEdit>>,
    pub out: Option<StageOut>,
    /// The entropy strip of `out`.
    pub strip: Option<Pixels>,
}

impl StepView {
    fn new(id: u64, step: Step) -> Self {
        let fields = step
            .op
            .args
            .iter()
            .zip(&step.args)
            .map(|(spec, value)| {
                let text = match value {
                    ArgValue::Str(s) | ArgValue::Toggle { string: s, .. } => s.clone(),
                    ArgValue::Num(n) => utilify_chef::format_number(*n),
                    ArgValue::Bool(_) => String::new(),
                };
                match spec.kind {
                    ArgKind::Bool { .. } | ArgKind::Choice { .. } | ArgKind::Selector { .. } => {
                        None
                    }
                    ArgKind::Text { .. } => {
                        let mut edit = TextEdit::new(text);
                        edit.set_return_inserts_newline(true);
                        Some(edit)
                    }
                    _ => Some(TextEdit::new(text)),
                }
            })
            .collect();
        StepView {
            id,
            step,
            fields,
            out: None,
            strip: None,
        }
    }
}

/// What the end of the chain holds.
pub enum Output<'a> {
    /// The last step's data (or the input, with no steps).
    Data(&'a Arc<Dish>, &'a Summary),
    Failed {
        step: usize,
        message: &'a str,
    },
    /// Stopped at a breakpoint; the data is what reached it.
    Paused {
        step: usize,
    },
    /// Nothing baked yet.
    Pending,
}

pub struct Pipeline {
    pub input: TextEdit,
    pub input_file: Option<InputFile>,
    /// The input as the chain sees it, built on the first bake after it
    /// changes.
    input_dish: Option<Arc<Dish>>,
    pub input_summary: Arc<Summary>,
    /// `input_summary` describes an older input. Cleared only when a bake
    /// that summarized the current input is applied, so a bake replaced
    /// before it lands doesn't leave the summary stale.
    pub input_summary_stale: bool,
    pub input_strip: Pixels,

    pub steps: Vec<StepView>,
    next_id: u64,

    pub selected: Sel,
    pub viewer: Viewer,
    pub auto_bake: bool,
    pub favourites: Vec<String>,

    /// The first step whose cached output is out of date.
    dirty_from: Option<usize>,
    /// Bumped by every change; a bake's result is only used if it still
    /// matches.
    generation: u64,
    pub baking: bool,
    /// The bake has run long enough to say so.
    pub busy: bool,
    /// Clock time at which a running bake counts as busy.
    pub busy_at: Option<f64>,
    pub last_took: Option<Duration>,
    /// `None` bakes on the calling thread (tests and headless runs).
    baker: Option<Baker>,

    session_path: Option<PathBuf>,
    /// The session changed and should be written once things are quiet.
    pub save_wanted: bool,
    pub save_at: Option<f64>,
    /// A corrupt session file was moved aside on load.
    pub recovered: Option<PathBuf>,
}

impl Pipeline {
    pub fn new(session: Session, session_path: Option<PathBuf>, baker: Option<Baker>) -> Self {
        let mut this = Pipeline {
            input: TextEdit::new(session.input.clone()),
            input_file: None,
            input_dish: None,
            input_summary: Arc::new(Summary::default()),
            input_summary_stale: true,
            input_strip: tex::strip(&[]),
            steps: vec![],
            next_id: 0,
            selected: Sel::Output,
            viewer: Viewer::default(),
            auto_bake: session.auto_bake,
            favourites: session.favourites.clone(),
            dirty_from: Some(0),
            generation: 0,
            baking: false,
            busy: false,
            busy_at: None,
            last_took: None,
            baker,
            session_path,
            save_wanted: false,
            save_at: None,
            recovered: None,
        };
        this.input.set_return_inserts_newline(true);
        for step in session.recipe().steps {
            this.push(step, None);
        }
        // The first bake runs whatever auto bake says, so the window opens
        // on results.
        this.request_bake(Duration::ZERO, None);
        this
    }

    /// The session as it would be saved now.
    pub fn session(&self) -> Session {
        let mut s = Session {
            recipe: self.recipe().to_json(),
            auto_bake: self.auto_bake,
            favourites: self.favourites.clone(),
            ..Session::default()
        };
        s.set_input(if self.input_file.is_some() {
            ""
        } else {
            &self.input.text
        });
        s
    }

    /// Write the session now, on this thread (the window is closing).
    pub fn save_now(&mut self) {
        self.save_wanted = false;
        self.save_at = None;
        if let Some(path) = &self.session_path
            && let Err(e) = session::save(path, &self.session())
        {
            log::warn!("Saving the workbench failed: {e}");
        }
    }

    /// Write the session on a background thread.
    pub fn save_soon(&mut self) {
        self.save_wanted = false;
        self.save_at = None;
        let Some(path) = self.session_path.clone() else {
            return;
        };
        let session = self.session();
        let spawned = rune::task::spawn("save-session", move || {
            if let Err(e) = session::save(&path, &session) {
                log::warn!("Saving the workbench failed: {e}");
            }
        });
        if let Err(e) = spawned {
            log::warn!("Couldn't start the save: {e}");
        }
    }

    pub fn recipe(&self) -> Recipe {
        Recipe {
            steps: self.steps.iter().map(|s| s.step.clone()).collect(),
        }
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.steps.iter().position(|s| s.id == id)
    }

    pub fn is_favourite(&self, name: &str) -> bool {
        self.favourites.iter().any(|f| f == name)
    }

    pub fn toggle_favourite(&mut self, name: &str) {
        if let Some(i) = self.favourites.iter().position(|f| f == name) {
            self.favourites.remove(i);
        } else {
            self.favourites.push(name.to_string());
        }
        self.save_wanted = true;
    }

    /// Whether step `i`'s cached output is waiting on a bake.
    pub fn is_stale(&self, i: usize) -> bool {
        self.dirty_from.is_some_and(|d| i >= d)
    }

    pub fn has_unbaked_changes(&self) -> bool {
        self.dirty_from.is_some() && !self.baking
    }

    /// The first step that failed or paused, if the chain stopped short.
    pub fn halt(&self) -> Option<usize> {
        self.steps
            .iter()
            .position(|s| s.out.as_ref().is_some_and(StageOut::halted))
    }

    pub fn output(&self) -> Output<'_> {
        if let Some(i) = self.halt() {
            return match &self.steps[i].out.as_ref().map(|o| &o.outcome) {
                Some(Outcome::Failed(message)) => Output::Failed { step: i, message },
                _ => Output::Paused { step: i },
            };
        }
        match self.steps.last() {
            None => match &self.input_dish {
                Some(dish) => Output::Data(dish, &self.input_summary),
                None => Output::Pending,
            },
            Some(last) => match &last.out {
                Some(StageOut {
                    dish: Some(dish),
                    summary,
                    ..
                }) => {
                    // A skipped last step shows what passed through it.
                    let summary = self.passed_summary(self.steps.len() - 1).unwrap_or(summary);
                    Output::Data(dish, summary)
                }
                _ => Output::Pending,
            },
        }
    }

    /// The summary of the data leaving step `i`: its own, or for a skipped
    /// step that of the nearest step before it that ran (or the input's).
    pub fn passed_summary(&self, i: usize) -> Option<&Summary> {
        for s in self.steps[..=i].iter().rev() {
            match s.out.as_ref()?.outcome {
                Outcome::Skipped => continue,
                Outcome::Ran => return s.out.as_ref().map(|o| &*o.summary),
                _ => return None,
            }
        }
        Some(&self.input_summary)
    }

    /// The bytes to copy or save for `sel`: text as UTF-8, bytes as they
    /// are.
    pub fn bytes_of(&self, sel: Sel) -> Option<Vec<u8>> {
        let dish = match sel {
            Sel::Input => self.input_dish.as_ref(),
            Sel::Step(id) => self.steps[self.index_of(id)?].out.as_ref()?.dish.as_ref(),
            Sel::Output => match self.output() {
                Output::Data(dish, _) => Some(dish),
                _ => None,
            },
        }?;
        Some(match &**dish {
            Dish::Bytes(b) => b.clone(),
            other => other.text().into_owned().into_bytes(),
        })
    }

    // ---- changes -------------------------------------------------------

    /// Step `from` or something after it changed: forget what is baking and
    /// bake again if auto bake is on.
    fn changed(&mut self, from: usize) {
        self.dirty_from = Some(self.dirty_from.map_or(from, |d| d.min(from)));
        self.generation += 1;
        if let Some(b) = &self.baker {
            b.invalidate(self.generation);
        }
        self.baking = false;
        self.busy = false;
        self.busy_at = None;
        self.save_wanted = true;
        if self.auto_bake {
            self.request_bake(BAKE_DELAY, None);
        }
    }

    pub fn input_changed(&mut self) {
        self.input_dish = None;
        self.input_summary_stale = true;
        self.changed(0);
    }

    fn push(&mut self, step: Step, at: Option<usize>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let view = StepView::new(id, step);
        match at {
            Some(i) if i <= self.steps.len() => self.steps.insert(i, view),
            _ => self.steps.push(view),
        }
        id
    }

    /// Add `op` at index `at` (or the end) and select it.
    pub fn add_op(&mut self, op: &'static Operation, at: Option<usize>) -> u64 {
        let at = at.map_or(self.steps.len(), |i| i.min(self.steps.len()));
        let id = self.push(Step::new(op), Some(at));
        self.selected = Sel::Step(id);
        self.changed(at);
        id
    }

    /// Where a new step goes by default: after the selected one, or at the
    /// end.
    pub fn insert_point(&self) -> usize {
        match self.selected {
            Sel::Input => 0,
            Sel::Step(id) => self.index_of(id).map_or(self.steps.len(), |i| i + 1),
            Sel::Output => self.steps.len(),
        }
    }

    pub fn remove(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.steps.remove(i);
            if self.selected == Sel::Step(id) {
                self.selected = Sel::Output;
            }
            self.changed(i);
        }
    }

    /// Move step `id` up (`-1`) or down (`1`).
    pub fn nudge(&mut self, id: u64, by: isize) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        let to = i as isize + by;
        if to < 0 || to as usize >= self.steps.len() {
            return;
        }
        self.steps.swap(i, to as usize);
        self.changed(i.min(to as usize));
    }

    /// Move step `id` to sit before step `before` (or at the end).
    pub fn move_before(&mut self, id: u64, before: Option<u64>) {
        if Some(id) == before {
            return;
        }
        let Some(from) = self.index_of(id) else {
            return;
        };
        let view = self.steps.remove(from);
        let to = before
            .and_then(|b| self.index_of(b))
            .unwrap_or(self.steps.len());
        self.steps.insert(to, view);
        if to != from {
            self.changed(from.min(to));
        }
    }

    pub fn toggle_disabled(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.steps[i].step.disabled ^= true;
            self.changed(i);
        }
    }

    pub fn toggle_breakpoint(&mut self, id: u64) {
        if let Some(i) = self.index_of(id) {
            self.steps[i].step.breakpoint ^= true;
            self.changed(i);
        }
    }

    pub fn set_arg(&mut self, id: u64, arg: usize, value: ArgValue) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        let view = &mut self.steps[i];
        if view.step.args.get(arg) == Some(&value) {
            return;
        }
        // A preset fills the argument's text field too.
        if let (ArgValue::Str(s), Some(Some(field))) = (&value, view.fields.get_mut(arg))
            && field.text != *s
        {
            field.replace_text_recorded(s.clone());
        }
        view.step.args[arg] = value;
        self.changed(i);
    }

    /// The format of a toggle argument changed (`Hex`, `UTF8`…).
    pub fn set_arg_format(&mut self, id: u64, arg: usize, format: &str) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        if let Some(ArgValue::Toggle { format: f, .. }) = self.steps[i].step.args.get_mut(arg)
            && f != format
        {
            *f = format.to_string();
            self.changed(i);
        }
    }

    /// An argument's text field changed: store it as its kind expects.
    pub fn arg_text_changed(&mut self, id: u64, arg: usize) {
        let Some(i) = self.index_of(id) else {
            return;
        };
        let view = &mut self.steps[i];
        let Some(Some(field)) = view.fields.get(arg) else {
            return;
        };
        let text = field.text.clone();
        let spec = view.step.op.args[arg];
        let value = match (spec.kind, &view.step.args[arg]) {
            (ArgKind::Number { .. }, _) => match text.trim().parse() {
                Ok(n) => ArgValue::Num(n),
                Err(_) => ArgValue::Str(text),
            },
            (_, ArgValue::Toggle { format, .. }) => ArgValue::Toggle {
                string: text,
                format: format.clone(),
            },
            _ => ArgValue::Str(text),
        };
        if view.step.args[arg] != value {
            view.step.args[arg] = value;
            self.changed(i);
        }
    }

    pub fn clear_recipe(&mut self) {
        if self.steps.is_empty() {
            return;
        }
        self.steps.clear();
        if matches!(self.selected, Sel::Step(_)) {
            self.selected = Sel::Output;
        }
        self.changed(0);
    }

    pub fn load_recipe(&mut self, recipe: Recipe) {
        self.steps.clear();
        for step in recipe.steps {
            self.push(step, None);
        }
        self.selected = Sel::Output;
        self.changed(0);
    }

    /// Use `bytes` as the input in place of the text field.
    pub fn set_input_bytes(&mut self, name: String, bytes: Vec<u8>) {
        self.input_file = Some(InputFile {
            name,
            bytes: Arc::new(Dish::Bytes(bytes)),
        });
        self.input_changed();
    }

    /// Drop the file and go back to the text field.
    pub fn type_input(&mut self) {
        if self.input_file.take().is_some() {
            self.input_changed();
        }
    }

    pub fn clear_input(&mut self) {
        self.input_file = None;
        self.input.replace_text_recorded("");
        self.input_changed();
    }

    /// Make the output the next input, as CyberChef's "replace input with
    /// output" does. Binary output stays bytes.
    pub fn output_to_input(&mut self) -> bool {
        let Output::Data(dish, _) = self.output() else {
            return false;
        };
        let dish = dish.clone();
        if dish.is_binary() {
            self.input_file = Some(InputFile {
                name: "Previous output".into(),
                bytes: dish,
            });
        } else {
            self.input_file = None;
            self.input.replace_text_recorded(dish.text().into_owned());
        }
        self.input_changed();
        true
    }

    pub fn set_auto_bake(&mut self, on: bool) {
        self.auto_bake = on;
        self.save_wanted = true;
        if on && self.dirty_from.is_some() {
            self.request_bake(Duration::ZERO, None);
        }
    }

    // ---- baking --------------------------------------------------------

    /// Bake the whole chain now, whatever is cached.
    pub fn bake_all(&mut self) {
        self.dirty_from = Some(0);
        self.generation += 1;
        self.request_bake(Duration::ZERO, None);
    }

    /// Run past the breakpoint the chain is paused at.
    pub fn step_past_breakpoint(&mut self) {
        let Some(i) = self.halt() else {
            return;
        };
        if !matches!(
            self.steps[i].out.as_ref().map(|o| &o.outcome),
            Some(Outcome::Paused)
        ) {
            return;
        }
        self.dirty_from = Some(self.dirty_from.map_or(i, |d| d.min(i)));
        self.generation += 1;
        self.request_bake(Duration::ZERO, Some(i));
    }

    fn input_dish(&mut self) -> Arc<Dish> {
        if let Some(d) = &self.input_dish {
            return d.clone();
        }
        let dish = match &self.input_file {
            Some(f) => f.bytes.clone(),
            None => Arc::new(Dish::Bytes(self.input.text.as_bytes().to_vec())),
        };
        self.input_dish = Some(dish.clone());
        dish
    }

    /// Bake from the first out-of-date step, after `delay`, unless another
    /// request comes in first.
    fn request_bake(&mut self, delay: Duration, resume: Option<usize>) {
        let Some(dirty) = self.dirty_from else {
            return;
        };
        let input = self.input_dish();
        let outs: Vec<Option<&StageOut>> = self.steps.iter().map(|s| s.out.as_ref()).collect();
        let from = engine::plan(&outs, dirty);
        let seed = match from {
            0 => input,
            n => match outs[n - 1].and_then(|o| o.dish.clone()) {
                Some(d) => d,
                None => input,
            },
        };
        let job = Job {
            generation: self.generation,
            steps: self.steps.iter().map(|s| s.step.clone()).collect(),
            from,
            seed,
            summarize_seed: from == 0 && self.input_summary_stale,
            resume,
            delay,
        };
        match &self.baker {
            Some(baker) => {
                self.baking = true;
                baker.submit(job);
            }
            None => {
                if let Some(report) = engine::run(&job, || false) {
                    self.apply(report);
                }
            }
        }
    }

    /// Take a finished bake. Returns false if it was for older data.
    pub fn apply(&mut self, report: Report) -> bool {
        if report.generation != self.generation {
            return false;
        }
        if let Some(summary) = report.seed_summary {
            self.input_strip = tex::strip(&summary.strip);
            self.input_summary = summary;
            self.input_summary_stale = false;
        }
        let ran = report.outs.len();
        let mut outs = report.outs.into_iter();
        for (i, view) in self.steps.iter_mut().enumerate().skip(report.from) {
            match outs.next() {
                Some(out) => {
                    view.strip =
                        matches!(out.outcome, Outcome::Ran).then(|| tex::strip(&out.summary.strip));
                    view.out = Some(out);
                }
                // After a halt: not run.
                None => {
                    debug_assert!(i >= report.from + ran);
                    view.out = None;
                    view.strip = None;
                }
            }
        }
        self.dirty_from = None;
        self.baking = false;
        self.busy = false;
        self.busy_at = None;
        self.last_took = Some(report.took);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_chef::find;

    fn pipeline(recipe: &str, input: &str) -> Pipeline {
        Pipeline::new(
            Session {
                recipe: recipe.into(),
                input: input.into(),
                ..Session::default()
            },
            None,
            None,
        )
    }

    fn out(p: &Pipeline) -> String {
        match p.output() {
            Output::Data(d, _) => d.text().into_owned(),
            Output::Failed { message, .. } => format!("failed: {message}"),
            Output::Paused { step } => format!("paused at {step}"),
            Output::Pending => "pending".into(),
        }
    }

    const TWO: &str =
        r#"[{"op":"To Base64","args":["A-Za-z0-9+/="]},{"op":"To Hex","args":["Space",0]}]"#;

    #[test]
    fn opens_baked() {
        let p = pipeline(TWO, "hi");
        assert_eq!(out(&p), "61 47 6b 3d");
        assert_eq!(p.input_summary.bytes, 2);
        assert!(p.steps.iter().all(|s| s.out.is_some() && s.strip.is_some()));
        assert!(!p.has_unbaked_changes());
    }

    #[test]
    fn no_steps_passes_the_input_through() {
        let p = pipeline("[]", "hi");
        assert_eq!(out(&p), "hi");
    }

    #[test]
    fn edits_rebake_and_keep_earlier_outputs() {
        let mut p = pipeline(TWO, "hi");
        let first = p.steps[0].out.as_ref().unwrap().dish.clone().unwrap();
        let id = p.steps[1].id;
        p.set_arg(id, 0, ArgValue::Str("Colon".into()));
        assert_eq!(out(&p), "61:47:6b:3d");
        // Step 0 wasn't run again: its output is the same allocation.
        let again = p.steps[0].out.as_ref().unwrap().dish.clone().unwrap();
        assert!(Arc::ptr_eq(&first, &again));
    }

    #[test]
    fn adding_removing_and_moving_steps() {
        let mut p = pipeline("[]", "hi");
        let hex = p.add_op(find("To Hex").unwrap(), None);
        assert_eq!(out(&p), "68 69");
        assert_eq!(p.selected, Sel::Step(hex));
        let b64 = p.add_op(find("To Base64").unwrap(), Some(0));
        assert_eq!(out(&p), "61 47 6b 3d");
        p.nudge(b64, 1);
        assert_eq!(out(&p), "NjggNjk=");
        p.nudge(b64, 1);
        assert_eq!(out(&p), "NjggNjk=", "already last");
        p.move_before(b64, Some(hex));
        assert_eq!(out(&p), "61 47 6b 3d");
        p.remove(b64);
        assert_eq!(out(&p), "68 69");
        assert_eq!(p.selected, Sel::Output);
        p.clear_recipe();
        assert_eq!(out(&p), "hi");
    }

    #[test]
    fn new_steps_go_after_the_selection() {
        let mut p = pipeline(TWO, "hi");
        assert_eq!(p.insert_point(), 2);
        p.selected = Sel::Step(p.steps[0].id);
        assert_eq!(p.insert_point(), 1);
        p.selected = Sel::Input;
        assert_eq!(p.insert_point(), 0);
    }

    #[test]
    fn a_failure_shows_in_place_and_stops_the_chain() {
        let mut p = pipeline(
            r#"[{"op":"From Hex","args":["Auto"]},{"op":"To Base64","args":["A-Za-z0-9+/="]}]"#,
            "zz!",
        );
        assert_eq!(p.halt(), Some(0));
        assert!(out(&p).starts_with("failed: "));
        assert!(p.steps[1].out.is_none(), "the step after it didn't run");
        // Disabling the failing step bakes without it.
        p.toggle_disabled(p.steps[0].id);
        assert_eq!(p.halt(), None);
        assert_eq!(out(&p), "enoh");
    }

    #[test]
    fn breakpoints_pause_and_step() {
        let mut p = pipeline(TWO, "hi");
        p.toggle_breakpoint(p.steps[1].id);
        assert_eq!(out(&p), "paused at 1");
        p.step_past_breakpoint();
        assert_eq!(out(&p), "61 47 6b 3d");
        // Any later change pauses there again.
        p.input.replace_text("ho");
        p.input_changed();
        assert_eq!(out(&p), "paused at 1");
    }

    #[test]
    fn manual_bake_waits_for_the_button() {
        let mut p = pipeline(TWO, "hi");
        p.set_auto_bake(false);
        p.input.replace_text("ho");
        p.input_changed();
        assert_eq!(out(&p), "61 47 6b 3d", "still the old output");
        assert!(p.has_unbaked_changes());
        assert!(p.is_stale(0) && p.is_stale(1));
        p.bake_all();
        assert_eq!(out(&p), "61 47 38 3d");
        assert!(!p.has_unbaked_changes());
        // Turning auto bake back on bakes pending changes.
        p.set_auto_bake(false);
        p.input.replace_text("hi");
        p.input_changed();
        p.set_auto_bake(true);
        assert_eq!(out(&p), "61 47 6b 3d");
    }

    #[test]
    fn a_recipe_edit_mid_bake_still_updates_the_input_summary() {
        use std::sync::mpsc;
        let (tx, rx) = mpsc::channel();
        let baker = Baker::spawn(move |r| {
            let _ = tx.send(r);
        });
        let mut p = Pipeline::new(
            Session {
                recipe: TWO.into(),
                input: "hi".into(),
                ..Session::default()
            },
            None,
            Some(baker),
        );
        let settle = |p: &mut Pipeline| {
            while p.dirty_from.is_some() {
                let r = rx.recv_timeout(Duration::from_secs(10)).unwrap();
                p.apply(r);
            }
        };
        settle(&mut p);
        assert_eq!(p.input_summary.bytes, 2);
        // Change the input, then edit a step before that bake lands: the
        // first bake is dropped and the second must summarize the input.
        p.input.replace_text("hello");
        p.input_changed();
        let id = p.steps[1].id;
        p.set_arg(id, 0, ArgValue::Str("Colon".into()));
        settle(&mut p);
        assert_eq!(p.input_summary.bytes, 5);
        assert!(!p.input_summary_stale);
    }

    #[test]
    fn text_fields_store_typed_values() {
        let mut p = pipeline(r#"[{"op":"To Hex","args":["Space",0]}]"#, "hi");
        let id = p.steps[0].id;
        p.steps[0].fields[1].as_mut().unwrap().replace_text("1");
        p.arg_text_changed(id, 1);
        assert_eq!(p.steps[0].step.args[1], ArgValue::Num(1.0));
        p.steps[0].fields[1].as_mut().unwrap().replace_text("x");
        p.arg_text_changed(id, 1);
        assert_eq!(p.steps[0].step.args[1], ArgValue::Str("x".into()));
    }

    #[test]
    fn files_and_output_can_be_the_input() {
        let mut p = pipeline(r#"[{"op":"To Hex","args":["Space",0]}]"#, "typed");
        p.set_input_bytes("a.bin".into(), vec![0xff, 0x00]);
        assert_eq!(out(&p), "ff 00");
        assert_eq!(p.session().input, "", "file input isn't saved");
        p.type_input();
        assert_eq!(out(&p), "74 79 70 65 64");
        assert!(p.output_to_input());
        assert_eq!(p.input.text, "74 79 70 65 64");
        p.clear_input();
        assert_eq!(out(&p), "");
    }

    #[test]
    fn the_session_round_trips() {
        let mut p = pipeline(TWO, "hi");
        p.toggle_favourite("To Hex");
        p.set_auto_bake(false);
        let s = p.session();
        assert_eq!(s.input, "hi");
        assert!(!s.auto_bake);
        assert_eq!(s.recipe().steps.len(), 2);
        assert_eq!(s.is_favourite("To Hex"), p.is_favourite("To Hex"));
    }

    #[test]
    fn copies_take_all_the_bytes() {
        let p = pipeline(TWO, "hi");
        assert_eq!(p.bytes_of(Sel::Input).unwrap(), b"hi");
        assert_eq!(p.bytes_of(Sel::Step(p.steps[0].id)).unwrap(), b"aGk=");
        assert_eq!(p.bytes_of(Sel::Output).unwrap(), b"61 47 6b 3d");
    }

    #[test]
    fn stale_results_are_ignored() {
        let mut p = pipeline(TWO, "hi");
        let old = Report {
            generation: p.generation.wrapping_sub(1),
            from: 0,
            outs: vec![],
            seed_summary: None,
            took: Duration::ZERO,
        };
        assert!(!p.apply(old));
        assert_eq!(out(&p), "61 47 6b 3d");
    }
}
