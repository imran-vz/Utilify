//! Baking off the UI thread, one step at a time, keeping every step's
//! output so an edit only re-runs the steps from the first one it changed.
//!
//! The UI owns the cache (each step's last [`StageOut`]); [`plan`] picks
//! where a bake has to start and what it starts from, [`run`] does the work
//! and [`Baker`] runs it on a worker thread, latest request wins.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};
use utilify_chef::{Dish, Step};

/// Columns in a stage's entropy strip.
pub const STRIP_COLS: usize = 96;
/// Characters of a stage's output kept for its one-line preview.
const PREVIEW_CHARS: usize = 400;
/// Operations recurse on nested data, so the worker gets a deep stack.
const WORKER_STACK: usize = 256 * 1024 * 1024;

/// What a dish holds, for the "type" readout.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Empty,
    Text,
    /// Bytes that aren't valid UTF-8.
    Binary,
    Html,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Empty => "empty",
            Kind::Text => "text",
            Kind::Binary => "binary",
            Kind::Html => "html",
        }
    }
}

/// The numbers and the preview shown for a stage's data, computed once on
/// the worker.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub bytes: usize,
    pub chars: usize,
    pub lines: usize,
    pub kind: Kind,
    /// Shannon entropy of the bytes, in bits per byte (0..=8).
    pub entropy: f32,
    /// The data cut into [`STRIP_COLS`] windows, each one's entropy as a
    /// shade 0..=64. Shorter data fills fewer columns.
    pub strip: Vec<u8>,
    /// The start of the data on one line: control characters shown as
    /// symbols, binary as hex.
    pub preview: String,
}

impl Summary {
    pub fn of(dish: &Dish) -> Summary {
        let bytes = dish.bytes();
        let kind = match dish {
            _ if dish.is_empty() => Kind::Empty,
            Dish::Html(_) => Kind::Html,
            _ if dish.is_binary() => Kind::Binary,
            _ => Kind::Text,
        };
        let (chars, lines, preview) = if kind == Kind::Binary {
            let mut hex = String::with_capacity(3 * 48);
            for b in bytes.iter().take(48) {
                if !hex.is_empty() {
                    hex.push(' ');
                }
                hex.push_str(&format!("{b:02x}"));
            }
            if bytes.len() > 48 {
                hex.push_str(" …");
            }
            (bytes.len(), 0, hex)
        } else {
            let text = dish.text();
            let lines = if text.is_empty() {
                0
            } else {
                text.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
            };
            (text.chars().count(), lines, one_line(&text))
        };
        Summary {
            bytes: bytes.len(),
            chars,
            lines,
            kind,
            entropy: entropy(&bytes),
            strip: strip(&bytes),
            preview,
        }
    }
}

impl Default for Summary {
    fn default() -> Self {
        Summary::of(&Dish::default())
    }
}

/// The first [`PREVIEW_CHARS`] characters on one line.
fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(PREVIEW_CHARS.min(text.len()) + 4);
    let mut n = 0;
    for c in text.chars() {
        if n == PREVIEW_CHARS {
            out.push('…');
            break;
        }
        out.push(match c {
            '\n' => '⏎',
            '\t' => '→',
            '\r' => '␍',
            c if c.is_control() => '·',
            c => c,
        });
        n += 1;
    }
    out
}

/// Shannon entropy in bits per byte.
pub fn entropy(bytes: &[u8]) -> f32 {
    if bytes.is_empty() {
        return 0.0;
    }
    let mut counts = [0u32; 256];
    for &b in bytes {
        counts[b as usize] += 1;
    }
    let n = bytes.len() as f32;
    counts
        .iter()
        .filter(|&&c| c > 0)
        .map(|&c| {
            let p = c as f32 / n;
            -p * p.log2()
        })
        .sum()
}

/// Entropy per window, as dither shades. A window is at least 16 bytes, so
/// short data fills only the first columns; a window's entropy is scaled by
/// the most its size allows, so a short run of distinct bytes reads as
/// dense, not empty.
fn strip(bytes: &[u8]) -> Vec<u8> {
    if bytes.is_empty() {
        return vec![];
    }
    let window = bytes.len().div_ceil(STRIP_COLS).max(16);
    bytes
        .chunks(window)
        .map(|w| {
            let most = (w.len().min(256) as f32).log2().max(1.0);
            let level = (entropy(w) / most).clamp(0.0, 1.0);
            // Keep even constant data faintly visible.
            (6.0 + level * 58.0).round() as u8
        })
        .collect()
}

/// How a step ended.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Ran,
    /// Disabled: its input passed through.
    Skipped,
    Failed(String),
    /// It has a breakpoint, so the bake stopped before it.
    Paused,
}

/// One step's result, kept by the UI until the step or anything before it
/// changes.
#[derive(Clone, Debug)]
pub struct StageOut {
    pub outcome: Outcome,
    /// The data after this step: its output, or its input passed through
    /// when skipped. `None` when it failed or paused.
    pub dish: Option<Arc<Dish>>,
    pub summary: Arc<Summary>,
    pub took: Duration,
}

impl StageOut {
    pub fn halted(&self) -> bool {
        matches!(self.outcome, Outcome::Failed(_) | Outcome::Paused)
    }
}

/// A bake request.
pub struct Job {
    /// Results are only used if this is still the newest request.
    pub generation: u64,
    pub steps: Vec<Step>,
    /// Index of the first step to run.
    pub from: usize,
    /// The data reaching step `from`.
    pub seed: Arc<Dish>,
    /// Summarise the seed too (it is the pipeline's input and it changed).
    pub summarize_seed: bool,
    /// A step whose breakpoint this bake runs past ("step").
    pub resume: Option<usize>,
    /// Wait this long for a newer request before starting.
    pub delay: Duration,
}

pub struct Report {
    pub generation: u64,
    pub from: usize,
    /// Results for steps `from..`, ending with the one that halted the
    /// bake, if any. Steps after a halt have no result.
    pub outs: Vec<StageOut>,
    pub seed_summary: Option<Arc<Summary>>,
    pub took: Duration,
}

/// Where a bake must start given the cache: the first changed step, or
/// earlier if a step before it has no data to hand on (never baked, failed
/// or paused). `outs[i]` is step `i`'s cached result.
pub fn plan(outs: &[Option<&StageOut>], dirty_from: usize) -> usize {
    let usable = outs
        .iter()
        .position(|o| o.is_none_or(|o| o.dish.is_none()))
        .unwrap_or(outs.len());
    dirty_from.min(usable)
}

/// Run `job`. Returns `None` if `cancelled` turned true between steps.
pub fn run(job: &Job, cancelled: impl Fn() -> bool) -> Option<Report> {
    let start = Instant::now();
    let seed_summary = job.summarize_seed.then(|| Arc::new(Summary::of(&job.seed)));
    let mut dish = job.seed.clone();
    let mut outs = Vec::with_capacity(job.steps.len().saturating_sub(job.from));
    for (i, step) in job.steps.iter().enumerate().skip(job.from) {
        if cancelled() {
            return None;
        }
        let began = Instant::now();
        if step.disabled {
            outs.push(StageOut {
                outcome: Outcome::Skipped,
                dish: Some(dish.clone()),
                summary: Arc::new(Summary::default()),
                took: Duration::ZERO,
            });
            continue;
        }
        if step.breakpoint && job.resume != Some(i) {
            outs.push(StageOut {
                outcome: Outcome::Paused,
                dish: None,
                summary: Arc::new(Summary::default()),
                took: Duration::ZERO,
            });
            break;
        }
        // The step consumes its input; the cache keeps the original.
        match step.op.apply(Dish::clone(&dish), &step.args) {
            Ok(next) => {
                let summary = Arc::new(Summary::of(&next));
                dish = Arc::new(next);
                outs.push(StageOut {
                    outcome: Outcome::Ran,
                    dish: Some(dish.clone()),
                    summary,
                    took: began.elapsed(),
                });
            }
            Err(e) => {
                outs.push(StageOut {
                    outcome: Outcome::Failed(e.0),
                    dish: None,
                    summary: Arc::new(Summary::default()),
                    took: began.elapsed(),
                });
                break;
            }
        }
    }
    Some(Report {
        generation: job.generation,
        from: job.from,
        outs,
        seed_summary,
        took: start.elapsed(),
    })
}

/// The worker thread. Dropping the `Baker` ends it.
pub struct Baker {
    jobs: mpsc::Sender<Job>,
    /// The newest generation asked for; older bakes stop between steps.
    newest: Arc<AtomicU64>,
}

impl Baker {
    /// `deliver` is called on the worker thread with each finished bake that
    /// is still the newest.
    pub fn spawn(deliver: impl Fn(Report) + Send + 'static) -> Baker {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let newest = Arc::new(AtomicU64::new(0));
        let seen = newest.clone();
        let spawned = std::thread::Builder::new()
            .name("bake".into())
            .stack_size(WORKER_STACK)
            .spawn(move || {
                while let Ok(mut job) = inbox.recv() {
                    // Debounce: a newer request replaces this one and
                    // restarts the wait.
                    let mut due = Instant::now() + job.delay;
                    loop {
                        let wait = due.saturating_duration_since(Instant::now());
                        match inbox.recv_timeout(wait) {
                            Ok(newer) => {
                                due = Instant::now() + newer.delay;
                                job = newer;
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    let generation = job.generation;
                    let stale = || seen.load(Ordering::Relaxed) != generation;
                    if let Some(report) = run(&job, stale)
                        && !stale()
                    {
                        deliver(report);
                    }
                }
            });
        if let Err(e) = spawned {
            log::error!("Couldn't start the bake thread: {e}");
        }
        Baker { jobs, newest }
    }

    /// Queue a bake; any older one is abandoned.
    pub fn submit(&self, job: Job) {
        self.newest.store(job.generation, Ordering::Relaxed);
        let _ = self.jobs.send(job);
    }

    /// Abandon whatever is baking: its result is for data that has changed.
    pub fn invalidate(&self, generation: u64) {
        self.newest.store(generation, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_chef::Recipe;

    fn recipe(json: &str) -> Vec<Step> {
        Recipe::parse(json).unwrap().steps
    }

    fn job(steps: Vec<Step>, input: &str) -> Job {
        Job {
            generation: 1,
            steps,
            from: 0,
            seed: Arc::new(Dish::Bytes(input.as_bytes().to_vec())),
            summarize_seed: true,
            resume: None,
            delay: Duration::ZERO,
        }
    }

    fn text(out: &StageOut) -> String {
        out.dish.as_ref().unwrap().text().into_owned()
    }

    const TWO: &str =
        r#"[{"op":"To Base64","args":["A-Za-z0-9+/="]},{"op":"To Hex","args":["Space",0]}]"#;

    #[test]
    fn keeps_every_steps_output() {
        let report = run(&job(recipe(TWO), "hi"), || false).unwrap();
        assert_eq!(report.outs.len(), 2);
        assert_eq!(text(&report.outs[0]), "aGk=");
        assert_eq!(text(&report.outs[1]), "61 47 6b 3d");
        assert_eq!(report.outs[0].summary.bytes, 4);
        assert_eq!(report.seed_summary.as_ref().unwrap().bytes, 2);
    }

    #[test]
    fn matches_the_engines_own_bake() {
        let steps = recipe(TWO);
        let whole = Recipe {
            steps: steps.clone(),
        }
        .bake(Dish::Bytes(b"hello world".to_vec()));
        let report = run(&job(steps, "hello world"), || false).unwrap();
        assert_eq!(text(report.outs.last().unwrap()), whole.dish.text());
    }

    #[test]
    fn rebakes_from_the_changed_step_only() {
        let mut steps = recipe(TWO);
        let first = run(&job(steps.clone(), "hi"), || false).unwrap();
        // Change the second step's delimiter: only it needs to run again.
        steps[1].args[0] = utilify_chef::ArgValue::Str("Colon".into());
        let cache: Vec<Option<&StageOut>> = first.outs.iter().map(Some).collect();
        let from = plan(&cache, 1);
        assert_eq!(from, 1);
        let again = run(
            &Job {
                from,
                seed: first.outs[0].dish.clone().unwrap(),
                summarize_seed: false,
                ..job(steps, "ignored: the seed is step 0's output")
            },
            || false,
        )
        .unwrap();
        assert_eq!(again.from, 1);
        assert_eq!(again.outs.len(), 1, "one step ran");
        assert_eq!(text(&again.outs[0]), "61:47:6b:3d");
        assert!(again.seed_summary.is_none());
    }

    #[test]
    fn plans_from_the_first_step_without_data() {
        let ok = StageOut {
            outcome: Outcome::Ran,
            dish: Some(Arc::new(Dish::default())),
            summary: Arc::new(Summary::default()),
            took: Duration::ZERO,
        };
        let failed = StageOut {
            outcome: Outcome::Failed("no".into()),
            dish: None,
            ..ok.clone()
        };
        assert_eq!(plan(&[Some(&ok), Some(&ok), Some(&ok)], 2), 2);
        assert_eq!(plan(&[Some(&ok), Some(&ok), Some(&ok)], 0), 0);
        // Nothing cached after step 0: start there even if step 2 changed.
        assert_eq!(plan(&[Some(&ok), None, None], 2), 1);
        assert_eq!(plan(&[Some(&ok), Some(&failed), None], 2), 1);
        assert_eq!(plan(&[], 0), 0);
        // Appending a step to a fully baked recipe runs only the new step.
        assert_eq!(plan(&[Some(&ok), Some(&ok), None], 2), 2);
    }

    #[test]
    fn a_failing_step_halts_and_reports_in_place() {
        let steps = recipe(
            r#"[{"op":"From Hex","args":["Auto"]},{"op":"To Base64","args":["A-Za-z0-9+/="]}]"#,
        );
        let report = run(&job(steps, "zz!"), || false).unwrap();
        assert_eq!(
            report.outs.len(),
            1,
            "the step after the failure didn't run"
        );
        let Outcome::Failed(message) = &report.outs[0].outcome else {
            panic!("From Hex took \"zz!\"");
        };
        assert!(!message.is_empty());
        assert!(report.outs[0].dish.is_none());
        assert!(report.outs[0].halted());
    }

    #[test]
    fn disabled_steps_pass_data_through() {
        let mut steps = recipe(TWO);
        steps[0].disabled = true;
        let report = run(&job(steps, "hi"), || false).unwrap();
        assert_eq!(report.outs[0].outcome, Outcome::Skipped);
        assert_eq!(text(&report.outs[0]), "hi");
        assert_eq!(text(&report.outs[1]), "68 69");
    }

    #[test]
    fn breakpoints_pause_until_resumed() {
        let mut steps = recipe(TWO);
        steps[1].breakpoint = true;
        let paused = run(&job(steps.clone(), "hi"), || false).unwrap();
        assert_eq!(paused.outs.len(), 2);
        assert_eq!(paused.outs[1].outcome, Outcome::Paused);
        assert!(paused.outs[1].halted());
        let resumed = run(
            &Job {
                from: 1,
                seed: paused.outs[0].dish.clone().unwrap(),
                resume: Some(1),
                ..job(steps, "")
            },
            || false,
        )
        .unwrap();
        assert_eq!(text(&resumed.outs[0]), "61 47 6b 3d");
    }

    #[test]
    fn a_cancelled_bake_reports_nothing() {
        assert!(run(&job(recipe(TWO), "hi"), || true).is_none());
    }

    #[test]
    fn the_worker_delivers_only_the_newest_request() {
        let (tx, rx) = mpsc::channel();
        let baker = Baker::spawn(move |r| {
            let _ = tx.send(r);
        });
        for generation in 1..=5 {
            baker.submit(Job {
                generation,
                delay: Duration::from_millis(30),
                ..job(recipe(TWO), &"x".repeat(generation as usize))
            });
        }
        let report = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(report.generation, 5);
        assert_eq!(report.seed_summary.unwrap().bytes, 5);
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    }

    #[test]
    fn summaries_describe_the_data() {
        let s = Summary::of(&Dish::Text("one\ntwo\tthree".into()));
        assert_eq!((s.bytes, s.chars, s.lines), (13, 13, 2));
        assert_eq!(s.kind, Kind::Text);
        assert_eq!(s.preview, "one⏎two→three");
        let b = Summary::of(&Dish::Bytes(vec![0xff, 0x00, 0x10]));
        assert_eq!(b.kind, Kind::Binary);
        assert_eq!(b.preview, "ff 00 10");
        assert_eq!(Summary::default().kind, Kind::Empty);
        assert!(Summary::default().strip.is_empty());
    }

    #[test]
    fn entropy_spans_zero_to_eight_bits() {
        assert_eq!(entropy(&[7; 100]), 0.0);
        let all: Vec<u8> = (0..=255).collect();
        assert!((entropy(&all) - 8.0).abs() < 1e-4);
        assert!((entropy(b"abab") - 1.0).abs() < 1e-4);
    }

    #[test]
    fn the_strip_grows_with_the_data_and_caps_at_its_width() {
        assert_eq!(strip(&[1; 10]).len(), 1);
        assert_eq!(strip(&[1; 160]).len(), 10);
        assert_eq!(strip(&vec![1; 1_000_000]).len(), STRIP_COLS);
        let noisy: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        assert!(strip(&noisy)[0] > strip(&[1; 4096])[0]);
    }
}
