//! The thread that downloads. It sleeps until there's something to fetch,
//! then drives every connection of every file itself through libcurl's multi
//! interface, so sixteen connections cost sockets, not threads.
//!
//! A file goes through three steps. The first connection asks for all of it
//! and learns its size, its name and whether the server hands out parts.
//! Then the file is cut into pieces and the other connections open. From
//! there on a connection that finishes its piece takes the next one, or half
//! of the biggest one left. The bytes go straight to their place in a
//! `.utilifydownload` file next to where the finished one will be.
//!
//! The list is saved every few seconds and on every change, so downloads
//! carry on after a quit, a crash or a restart.

use super::plan::{self, Ask, Head, OPEN_END, Piece, Verdict, judge};
use super::{Download, DownloadSettings, Opt, Options, Snapshot, State, names};
use curl::easy::{Easy2, Handler, HttpVersion, List, WriteError};
use curl::multi::{Easy2Handle, Multi};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// How often a running download is shown anew.
const PUBLISH_EVERY: Duration = Duration::from_millis(500);
/// How often positions are saved while something runs.
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// How long a removed download can be brought back; then its partial file
/// is deleted.
pub const UNDO_FOR: Duration = Duration::from_secs(15);
/// The speed shown is the average over this long.
const RATE_OVER: Duration = Duration::from_secs(4);
/// Finished downloads remembered.
const KEEP_DONE: usize = 50;
const MB: u64 = 1_000_000;

/// A download to add.
#[derive(Clone, Debug, Default)]
pub struct Add {
    /// As [`names::parse_url`] returns it.
    pub url: String,
    /// The file's name, instead of the server's.
    pub name: Option<String>,
    /// Instead of the folder in the settings.
    pub dir: Option<PathBuf>,
    /// Instead of the options in force, for this one only.
    pub options: Option<Options>,
}

enum Command {
    Add(u64, Add),
    /// One, or all that are active.
    Pause(Option<u64>),
    /// One (a failed one is tried again), or all that are paused.
    Resume(Option<u64>),
    Remove(u64),
    Restore(u64),
    ClearDone,
    Settings(Box<DownloadSettings>),
    Shutdown(mpsc::Sender<()>),
}

/// The handle to the download thread.
pub struct DownloadService {
    tx: mpsc::Sender<Command>,
    next_id: u64,
}

impl DownloadService {
    /// Starts the thread with the list saved at `queue`. `publish` runs on
    /// it: once at the start, after every change, and twice a second while
    /// something downloads.
    pub fn spawn(
        settings: DownloadSettings,
        queue: Option<PathBuf>,
        publish: impl FnMut(Snapshot) + Send + 'static,
    ) -> Self {
        let stored: Queue = queue
            .as_deref()
            .and_then(|p| crate::load_json(p, "the download list"))
            .unwrap_or_default();
        let next_id = stored.jobs.iter().map(|j| j.id).max().unwrap_or(0) + 1;
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("downloads".into())
            .spawn(move || Worker::new(settings, stored, queue, Box::new(publish)).run(&rx));
        if let Err(e) = spawned {
            log::error!("Starting the download thread failed: {e}");
        }
        Self { tx, next_id }
    }

    fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }

    /// Adds a download and returns its id.
    pub fn add(&mut self, add: Add) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(Command::Add(id, add));
        id
    }

    /// Pauses one, or everything that's running or waiting.
    pub fn pause(&self, id: Option<u64>) {
        self.send(Command::Pause(id));
    }

    /// Resumes one (or tries a failed one again), or everything paused.
    pub fn resume(&self, id: Option<u64>) {
        self.send(Command::Resume(id));
    }

    /// Takes one off the list, stopping it if it isn't finished. It can be
    /// brought back for [`UNDO_FOR`]; after that an unfinished one's partial
    /// file is deleted. A finished file always stays.
    pub fn remove(&self, id: u64) {
        self.send(Command::Remove(id));
    }

    pub fn restore(&self, id: u64) {
        self.send(Command::Restore(id));
    }

    /// Takes the finished ones off the list.
    pub fn clear_done(&self) {
        self.send(Command::ClearDone);
    }

    /// Applies at once, to what's running too.
    pub fn set_settings(&self, settings: DownloadSettings) {
        self.send(Command::Settings(Box::new(settings)));
    }

    /// Stops everything and saves where it got to. False if that took
    /// longer than `within`.
    pub fn shutdown(&self, within: Duration) -> bool {
        let (tx, rx) = mpsc::channel();
        self.tx.send(Command::Shutdown(tx)).is_err() || rx.recv_timeout(within).is_ok()
    }
}

/// What `download-queue.json` holds.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Queue {
    jobs: Vec<Stored>,
}

#[derive(Serialize, Deserialize)]
struct Stored {
    id: u64,
    url: String,
    dir: PathBuf,
    name: String,
    #[serde(default)]
    named: bool,
    #[serde(default)]
    part: Option<PathBuf>,
    state: State,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    ranges: Option<bool>,
    /// (start, position, end); no end for a size the server didn't give.
    #[serde(default)]
    pieces: Vec<(u64, u64, Option<u64>)>,
    #[serde(default)]
    options: Option<Options>,
    added: u64,
    #[serde(default)]
    finished: Option<u64>,
    #[serde(default)]
    error: Option<String>,
}

/// What all connections of one file share.
struct Flow {
    file: RefCell<Option<File>>,
    /// Set when a write failed: the disk is full, or gone.
    io_error: RefCell<Option<io::Error>>,
    received: Cell<u64>,
    /// Bytes that may still be taken under the speed limit. Goes below zero
    /// by at most one read.
    budget: Cell<i64>,
    limited: Cell<bool>,
    refilled: Cell<Instant>,
}

impl Flow {
    fn new(file: Option<File>) -> Rc<Self> {
        Rc::new(Self {
            file: RefCell::new(file),
            io_error: RefCell::new(None),
            received: Cell::new(0),
            budget: Cell::new(0),
            limited: Cell::new(false),
            refilled: Cell::new(Instant::now()),
        })
    }

    /// Earns the time since the last call at `limit` bytes per second.
    fn refill(&self, limit: u64, now: Instant) {
        let dt = now
            .saturating_duration_since(self.refilled.replace(now))
            .as_secs_f64();
        self.limited.set(limit > 0);
        if limit > 0 {
            // At most a quarter of a second saved up, so it stays even.
            let most = (limit / 4).max(16 * 1024) as i64;
            let earned = (limit as f64 * dt) as i64;
            self.budget
                .set(self.budget.get().saturating_add(earned).min(most));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// No body yet.
    Waiting,
    /// The first bytes are here and held until the headers are judged.
    Held,
    Open,
}

/// Takes one connection's answer.
struct Sink {
    piece: Rc<Piece>,
    flow: Rc<Flow>,
    head: Head,
    gate: Gate,
    /// Held back by the speed limit.
    throttled: bool,
    /// The last time something arrived.
    last_at: Instant,
}

impl Handler for Sink {
    fn header(&mut self, data: &[u8]) -> bool {
        self.head.line(data);
        self.last_at = Instant::now();
        true
    }

    fn write(&mut self, data: &[u8]) -> Result<usize, WriteError> {
        if self.gate != Gate::Open {
            self.gate = Gate::Held;
            return Err(WriteError::Pause);
        }
        if self.flow.limited.get() && self.flow.budget.get() <= 0 {
            self.throttled = true;
            return Err(WriteError::Pause);
        }
        // Past the end: another connection has that part. Taking less than
        // there is closes the connection.
        let n = (data.len() as u64).min(self.piece.left()) as usize;
        if n == 0 {
            return Ok(0);
        }
        let at = self.piece.pos.get();
        let result = match &*self.flow.file.borrow() {
            Some(f) => f.write_all_at(&data[..n], at),
            None => Err(io::ErrorKind::NotFound.into()),
        };
        if let Err(e) = result {
            self.flow.io_error.borrow_mut().get_or_insert(e);
            return Ok(0);
        }
        self.piece.pos.set(at + n as u64);
        self.flow.received.set(self.flow.received.get() + n as u64);
        self.flow.budget.set(self.flow.budget.get() - n as i64);
        self.last_at = Instant::now();
        Ok(n)
    }
}

/// An open connection.
struct Conn {
    handle: Easy2Handle<Sink>,
    token: usize,
    piece: Rc<Piece>,
    ask: Ask,
    /// Where the request ends, to tell whether the piece was cut since.
    asked_end: u64,
}

impl Conn {
    fn sink(&self) -> &Sink {
        self.handle.get_ref()
    }

    /// Where the answer came from, after redirects.
    fn final_url(&self) -> Option<String> {
        let mut url: *const std::ffi::c_char = std::ptr::null();
        // SAFETY: a live handle, and the info asked for is a string that
        // curl keeps until the handle goes; it's copied here.
        unsafe {
            let code = curl_sys::curl_easy_getinfo(
                self.handle.raw(),
                curl_sys::CURLINFO_EFFECTIVE_URL,
                &mut url,
            );
            if code != curl_sys::CURLE_OK || url.is_null() {
                return None;
            }
            Some(std::ffi::CStr::from_ptr(url).to_str().ok()?.to_string())
        }
    }
}

/// Bytes over the last [`RATE_OVER`].
#[derive(Default)]
struct Meter(VecDeque<(Instant, u64)>);

impl Meter {
    fn sample(&mut self, now: Instant, total: u64) {
        self.0.push_back((now, total));
        while self.0.len() > 2 && now.duration_since(self.0[1].0) >= RATE_OVER {
            self.0.pop_front();
        }
    }

    fn rate(&self) -> f64 {
        let (Some(a), Some(b)) = (self.0.front(), self.0.back()) else {
            return 0.0;
        };
        let secs = b.0.duration_since(a.0).as_secs_f64();
        if secs < 0.05 {
            return 0.0;
        }
        b.1.saturating_sub(a.1) as f64 / secs
    }
}

struct Job {
    id: u64,
    url: String,
    dir: PathBuf,
    /// The final name once the partial file exists, a guess before.
    name: String,
    /// The name was asked for, so the server's isn't used.
    named: bool,
    part: Option<PathBuf>,
    state: State,
    size: Option<u64>,
    version: Option<String>,
    /// Whether the server hands out parts; `None` until it has answered.
    ranges: Option<bool>,
    pieces: Vec<Rc<Piece>>,
    own: Option<Options>,
    added: u64,
    finished: Option<u64>,
    error: Option<String>,

    /// An answer has been taken, so size, version and pieces are real.
    known: bool,
    conns: Vec<Conn>,
    flow: Rc<Flow>,
    /// Fewer connections than asked for, because the server turned some away.
    cap: Option<usize>,
    /// Times the file turned out to have changed, this run.
    restarts: u32,
    final_url: Option<String>,
    meter: Meter,
    trouble: Option<String>,
    /// State and `known` when the list was last shown and saved.
    settled: (State, bool),
}

/// What [`Job`]s need to open connections.
struct Net<'a> {
    multi: &'a Multi,
    next_token: &'a mut usize,
    now: Instant,
}

impl Job {
    fn new(id: u64, add: Add, dir: PathBuf) -> Self {
        let asked = add.name.as_deref().and_then(names::clean);
        Self {
            id,
            name: asked
                .clone()
                .or_else(|| names::from_url(&add.url))
                .unwrap_or_else(|| "download".into()),
            named: asked.is_some(),
            url: add.url,
            dir,
            part: None,
            state: State::Queued,
            size: None,
            version: None,
            ranges: None,
            pieces: Vec::new(),
            own: add.options,
            added: crate::disk_history::unix_now(),
            finished: None,
            error: None,
            known: false,
            conns: Vec::new(),
            flow: Flow::new(None),
            cap: None,
            restarts: 0,
            final_url: None,
            meter: Meter::default(),
            trouble: None,
            settled: (State::Queued, false),
        }
    }

    fn from_stored(s: Stored) -> Self {
        let mut j = Job::new(
            s.id,
            Add {
                url: s.url,
                ..Add::default()
            },
            s.dir,
        );
        j.name = names::clean(&s.name).unwrap_or(j.name);
        j.named = s.named;
        j.part = s.part;
        j.state = match s.state {
            State::Running => State::Queued,
            other => other,
        };
        j.size = s.size;
        j.version = s.version;
        j.ranges = s.ranges;
        j.pieces = s
            .pieces
            .into_iter()
            .map(|(start, pos, end)| Piece::new(start, pos, end.unwrap_or(OPEN_END)))
            .collect();
        j.own = s.options;
        j.added = s.added;
        j.finished = s.finished;
        j.error = s.error;
        // Pieces that don't line up would leave a hole in the file.
        let mut at = 0;
        let whole = j.pieces.iter().all(|p| {
            let fits = p.start == at && p.pos.get() >= p.start && p.pos.get() <= p.end.get();
            at = p.end.get();
            fits
        }) && j.size.is_none_or(|s| s == at);
        j.known = !j.pieces.is_empty() && whole;
        if !j.known {
            j.pieces.clear();
        }
        j
    }

    fn to_stored(&self) -> Stored {
        Stored {
            id: self.id,
            url: self.url.clone(),
            dir: self.dir.clone(),
            name: self.name.clone(),
            named: self.named,
            part: self.part.clone(),
            state: self.state,
            size: self.size,
            version: self.version.clone(),
            ranges: self.ranges,
            pieces: if self.known && self.state != State::Done {
                let end = |p: &Piece| Some(p.end.get()).filter(|e| *e != OPEN_END);
                self.pieces
                    .iter()
                    .map(|p| (p.start, p.pos.get(), end(p)))
                    .collect()
            } else {
                Vec::new()
            },
            options: self.own,
            added: self.added,
            finished: self.finished,
            error: self.error.clone(),
        }
    }

    fn done_bytes(&self) -> u64 {
        match self.state {
            State::Done => self.size.unwrap_or(0),
            _ => self.pieces.iter().map(|p| p.pos.get() - p.start).sum(),
        }
    }

    fn show(&self, options: &Options, now: Instant) -> Download {
        let running = self.state == State::Running;
        Download {
            id: self.id,
            url: self.url.clone(),
            name: self.name.clone(),
            dir: self.dir.clone(),
            state: self.state,
            size: self.size,
            done: self.done_bytes(),
            rate: if running { self.meter.rate() } else { 0.0 },
            connections: self.conns.len() as u32,
            pieces: plan::ranges(&self.pieces),
            heads: self.conns.iter().map(|c| c.piece.pos.get()).collect(),
            error: self.error.clone(),
            note: running.then(|| self.note(options, now)).flatten(),
            added: self.added,
            finished: self.finished,
        }
    }

    fn note(&self, options: &Options, now: Instant) -> Option<String> {
        if self.conns.is_empty()
            && let Some(at) = self.pieces.iter().filter_map(|p| p.retry_at.get()).min()
        {
            let secs = at.saturating_duration_since(now).as_secs_f64().ceil() as u64;
            let why = self.trouble.as_deref().unwrap_or("The connection was lost");
            return Some(format!("{why}. Trying again in {secs} s"));
        }
        if self.ranges == Some(false) && self.known && options.connections > 1 {
            return Some("This server only allows one connection".into());
        }
        match self.cap {
            Some(1) => Some("The server turned away more than one connection".into()),
            Some(n) if (n as u32) < options.connections => {
                Some(format!("The server turned away more than {n} connections"))
            }
            _ => None,
        }
    }

    /// Its turn: open the partial file if there is one and carry on.
    fn begin(&mut self) {
        self.state = State::Running;
        self.error = None;
        self.trouble = None;
        self.finished = None;
        self.cap = None;
        self.restarts = 0;
        self.final_url = None;
        self.meter = Meter::default();
        self.flow = Flow::new(None);
        for p in &self.pieces {
            p.fails.set(0);
            p.retry_at.set(None);
        }
        // Without ranges it can only start over.
        if self.ranges == Some(false) {
            self.ranges = None;
            self.known = false;
        }
        if !self.known || self.part.is_none() {
            self.start_over(0, None);
        }
        let Some(part) = &self.part else { return };
        match File::options().write(true).open(part) {
            Ok(f) => *self.flow.file.borrow_mut() = Some(f),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Deleted behind our back.
                self.part = None;
                self.start_over(0, None);
            }
            Err(e) => self.fail(io_text(&e)),
        }
    }

    /// Forgets the pieces: the next request asks for the whole file again.
    fn start_over(&mut self, fails: u32, retry_at: Option<Instant>) {
        self.known = false;
        self.size = None;
        self.version = None;
        let p = Piece::new(0, 0, OPEN_END);
        p.fails.set(fails);
        p.retry_at.set(retry_at);
        self.pieces = vec![p];
    }

    /// Closes the connections and the file, keeping what's in.
    fn halt(&mut self, multi: Option<&Multi>) {
        while !self.conns.is_empty() {
            self.close(multi, self.conns.len() - 1);
        }
        self.flow.file.borrow_mut().take();
        if !self.known {
            self.pieces.clear();
        }
    }

    fn close(&mut self, multi: Option<&Multi>, i: usize) {
        let c = self.conns.remove(i);
        c.piece.busy.set(false);
        if let Some(m) = multi
            && let Err(e) = m.remove2(c.handle)
        {
            log::warn!("Closing a download connection failed: {e}");
        }
    }

    fn fail(&mut self, why: String) {
        log::info!("Download {} failed: {why}", self.id);
        self.error = Some(why);
        self.state = State::Failed;
    }

    fn open(&mut self, net: &mut Net, piece: &Rc<Piece>) {
        let (from, end) = (piece.pos.get(), piece.end.get());
        let ask = Ask {
            from,
            ranged: self.ranges != Some(false),
            first: !self.known,
            size: self.size,
            version: self.version.clone(),
        };
        let url = self.final_url.as_ref().unwrap_or(&self.url);
        let easy = request(
            url,
            &ask,
            end,
            Sink {
                piece: piece.clone(),
                flow: self.flow.clone(),
                head: Head::default(),
                gate: Gate::Waiting,
                throttled: false,
                last_at: net.now,
            },
        );
        let token = *net.next_token;
        *net.next_token += 1;
        let handle = easy
            .map_err(|e| e.to_string())
            .and_then(|e| net.multi.add2(e).map_err(|e| e.to_string()))
            .and_then(|mut h| h.set_token(token).map(|()| h).map_err(|e| e.to_string()));
        match handle {
            Ok(handle) => {
                piece.busy.set(true);
                piece.retry_at.set(None);
                self.conns.push(Conn {
                    handle,
                    token,
                    piece: piece.clone(),
                    ask,
                    asked_end: end,
                });
            }
            Err(e) => {
                log::warn!("Opening a download connection failed: {e}");
                self.fail("Couldn't open a connection".into());
            }
        }
    }

    /// One round: judge answers, keep to the speed limit, give up on silent
    /// connections, and open what's missing.
    fn step(&mut self, net: &mut Net, options: &Options) {
        let io_error = self.flow.io_error.borrow_mut().take();
        if let Some(e) = io_error {
            return self.fail(io_text(&e));
        }
        while let Some(i) = self.conns.iter().position(|c| c.sink().gate == Gate::Held) {
            self.answer(net, options, i, false);
            if self.state != State::Running {
                return;
            }
        }

        self.flow.refill(u64::from(options.limit) * 1000, net.now);
        for c in &mut self.conns {
            let free = !self.flow.limited.get() || self.flow.budget.get() > 0;
            if free && c.sink().throttled {
                let sink = c.handle.get_mut();
                sink.throttled = false;
                sink.last_at = net.now;
                unpause(c);
            }
        }

        let patience = Duration::from_secs(u64::from(options.timeout));
        while let Some(i) = self.conns.iter().position(|c| {
            let s = c.sink();
            !s.throttled && net.now.saturating_duration_since(s.last_at) > patience
        }) {
            let host = names::host(&self.url);
            let why = match self.conns[i].sink().head.status {
                0 => format!("{host} didn't answer"),
                _ => format!("{host} stopped sending"),
            };
            self.lost(net, options, i, why);
            if self.state != State::Running {
                return;
            }
        }

        // The rest of these went to another connection; the server would go
        // on sending it.
        while let Some(i) = self
            .conns
            .iter()
            .position(|c| c.piece.is_done() && c.asked_end != c.piece.end.get())
        {
            self.close(Some(net.multi), i);
        }

        if self.known && self.pieces.iter().all(|p| p.is_done()) {
            return self.finish(net.multi);
        }

        let mut most = options.connections as usize;
        if !self.known || self.ranges == Some(false) {
            most = 1;
        }
        let most = most.min(self.cap.unwrap_or(usize::MAX)).max(1);
        while self.conns.len() > most {
            self.close(Some(net.multi), self.conns.len() - 1);
        }
        while self.conns.len() < most {
            let min_split = u64::from(options.min_split) * MB;
            let Some(p) = plan::next_piece(&mut self.pieces, min_split, net.now) else {
                break;
            };
            self.open(net, &p);
            if self.state != State::Running {
                return;
            }
        }
    }

    /// Acts on the headers of connection `i`. `over` when the answer has
    /// already ended, so there's nothing to let through.
    fn answer(&mut self, net: &mut Net, options: &Options, i: usize, over: bool) {
        let c = &self.conns[i];
        match judge(&c.sink().head, &c.ask) {
            Verdict::Take => {
                if c.ask.first
                    && let Err(e) = self.learn(i, options)
                {
                    return self.fail(io_text(&e));
                }
                let c = &mut self.conns[i];
                let sink = c.handle.get_mut();
                sink.gate = Gate::Open;
                sink.last_at = net.now;
                if !over {
                    unpause(c);
                }
            }
            Verdict::NoRanges => {
                // The first connection asked for everything, so it can go on
                // to the end by itself.
                let keep = self.conns.iter().position(|c| {
                    c.asked_end == OPEN_END
                        && c.piece.start == 0
                        && c.sink().gate == Gate::Open
                        && !c.piece.is_done()
                });
                self.ranges = Some(false);
                match keep {
                    Some(k) => {
                        let token = self.conns[k].token;
                        while let Some(j) = self.conns.iter().position(|c| c.token != token) {
                            self.close(Some(net.multi), j);
                        }
                        let p = self.conns[0].piece.clone();
                        p.end.set(self.size.unwrap_or(OPEN_END));
                        self.pieces = vec![p];
                    }
                    None => {
                        self.close_all(net.multi);
                        self.start_over(0, None);
                    }
                }
            }
            Verdict::AskPlain => {
                self.close(Some(net.multi), i);
                self.ranges = Some(false);
                self.start_over(0, None);
            }
            Verdict::Empty => {
                if let Err(e) = self.learn(i, options) {
                    return self.fail(io_text(&e));
                }
                self.close(Some(net.multi), i);
                self.size = Some(0);
                self.pieces = vec![Piece::new(0, 0, 0)];
            }
            Verdict::Changed => {
                self.close_all(net.multi);
                self.restarts += 1;
                self.final_url = None;
                // Different servers behind one name can disagree on the
                // version for ever. One connection doesn't mind.
                self.ranges = (self.restarts > 1).then_some(false);
                self.start_over(0, None);
            }
            Verdict::Refused { why, again, after } => {
                let piece = c.piece.clone();
                self.close(Some(net.multi), i);
                if !self.conns.is_empty() {
                    // Too many for this server: make do with the others.
                    self.cap = Some(self.conns.len());
                    return;
                }
                // The address a redirect led to may have run out.
                let stale = self.final_url.take().is_some();
                if again || stale {
                    self.missed(&piece, options, why, after, net.now);
                } else {
                    self.fail(why);
                }
            }
        }
    }

    fn close_all(&mut self, multi: &Multi) {
        while !self.conns.is_empty() {
            self.close(Some(multi), self.conns.len() - 1);
        }
    }

    /// Takes size, version and name from the first answer, and makes the
    /// file.
    fn learn(&mut self, i: usize, options: &Options) -> io::Result<()> {
        let c = &self.conns[i];
        let head = c.sink().head.clone();
        self.final_url = c.final_url();
        let partial = head.status == 206;
        self.size = match partial {
            true => head.range.and_then(|(_, total)| total),
            false => head.length,
        };
        self.version = head.version();
        self.ranges =
            Some(c.ask.ranged && (partial || (head.accepts_ranges && self.size.is_some())));
        let piece = c.piece.clone();
        if self.part.is_none() {
            if !self.named {
                self.name = head
                    .disposition
                    .as_deref()
                    .and_then(names::from_disposition)
                    .or_else(|| self.final_url.as_deref().and_then(names::from_url))
                    .unwrap_or_else(|| self.name.clone());
            }
            std::fs::create_dir_all(&self.dir)?;
            let (name, part, file) = reserve(&self.dir, &self.name)?;
            self.name = name;
            self.part = Some(part);
            *self.flow.file.borrow_mut() = Some(file);
        }
        if let Some(f) = &*self.flow.file.borrow() {
            // Takes no space yet, and a file this big may not fit the disk's
            // format: better to hear it now.
            f.set_len(0)?;
            f.set_len(self.size.unwrap_or(0))?;
        }
        piece.end.set(self.size.unwrap_or(OPEN_END));
        self.known = true;
        if self.ranges == Some(true) {
            let min_split = u64::from(options.min_split) * MB;
            plan::cut_evenly(&mut self.pieces, options.connections, min_split);
        }
        Ok(())
    }

    /// Connection `i` ended by itself.
    fn ended(
        &mut self,
        net: &mut Net,
        options: &Options,
        i: usize,
        result: Result<(), curl::Error>,
    ) {
        let io_error = self.flow.io_error.borrow_mut().take();
        if let Some(e) = io_error {
            return self.fail(io_text(&e));
        }
        let s = self.conns[i].sink();
        if s.gate != Gate::Open && s.head.status != 0 && (result.is_ok() || s.head.status >= 400) {
            let token = self.conns[i].token;
            self.answer(net, options, i, true);
            // Unless it was good and still has to be counted.
            if self.state != State::Running || self.conns.get(i).is_none_or(|c| c.token != token) {
                return;
            }
        }
        let piece = self.conns[i].piece.clone();
        if result.is_ok() && piece.end.get() == OPEN_END {
            self.size = Some(piece.pos.get());
            piece.end.set(piece.pos.get());
        }
        if piece.is_done() {
            return self.close(Some(net.multi), i);
        }
        let host = names::host(&self.url);
        let why = match result {
            Ok(()) => format!("{host} closed the connection early"),
            Err(e) => curl_text(&e, host),
        };
        self.lost(net, options, i, why);
    }

    /// Connection `i` broke.
    fn lost(&mut self, net: &mut Net, options: &Options, i: usize, why: String) {
        let c = &self.conns[i];
        let (piece, from) = (c.piece.clone(), c.ask.from);
        self.close(Some(net.multi), i);
        if self.known && self.ranges == Some(false) {
            // No picking up where it broke.
            let fails = piece.fails.get();
            self.start_over(fails, None);
            let piece = self.pieces[0].clone();
            return self.missed(&piece, options, why, None, net.now);
        }
        if piece.pos.get() > from {
            piece.fails.set(0);
        }
        self.missed(&piece, options, why, None, net.now);
    }

    /// Counts a failed attempt at `piece`, and gives up after too many.
    fn missed(
        &mut self,
        piece: &Piece,
        options: &Options,
        why: String,
        after: Option<Duration>,
        now: Instant,
    ) {
        let fails = piece.fails.get() + 1;
        piece.fails.set(fails);
        if fails >= options.tries {
            if !self.conns.iter().any(|c| c.sink().gate == Gate::Open) {
                return self.fail(why);
            }
            // The others are getting through. Leave this piece to them.
            piece.fails.set(0);
            self.cap = Some(self.conns.len());
        }
        let wait = plan::backoff(fails).max(after.unwrap_or_default());
        piece.retry_at.set(Some(now + wait));
        self.trouble = Some(why);
    }

    /// Everything is in: give the file its name.
    fn finish(&mut self, multi: &Multi) {
        self.close_all(multi);
        self.flow.file.borrow_mut().take();
        let Some(part) = self.part.clone() else {
            return self.fail("The partial file is gone".into());
        };
        mark_quarantined(&part);
        match place(&part, &self.dir, &self.name) {
            Ok(name) => {
                self.name = name;
                self.part = None;
                self.size = Some(self.size.unwrap_or(0));
                self.state = State::Done;
                self.finished = Some(crate::disk_history::unix_now());
                self.trouble = None;
                self.pieces.clear();
            }
            Err(e) => self.fail(io_text(&e)),
        }
    }

    fn delete_partial(&self) {
        if let Some(part) = &self.part
            && self.state != State::Done
            && let Err(e) = std::fs::remove_file(part)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("Deleting a partial download failed: {e}");
        }
    }
}

/// Lets a held or throttled connection go on. curl hands over what it has
/// right away, through [`Sink::write`].
fn unpause(c: &Conn) {
    // An error here is a short write: the piece is full, or writing failed.
    // Both are looked at in the next round.
    let _ = c.handle.unpause_write();
}

fn request(url: &str, ask: &Ask, end: u64, sink: Sink) -> Result<Easy2<Sink>, curl::Error> {
    let mut e = Easy2::new(sink);
    e.url(url)?;
    // Connections of one file have to be separate ones; over HTTP/2 they'd
    // share one.
    e.http_version(HttpVersion::V11)?;
    e.follow_location(true)?;
    e.max_redirections(10)?;
    // Some links hand out a cookie on the way and ask for it at the end.
    e.cookie_file("")?;
    e.useragent(concat!("Utilify/", env!("CARGO_PKG_VERSION")))?;
    e.buffer_size(128 * 1024)?;
    e.tcp_keepalive(true)?;
    e.signal(false)?;
    let mut headers = List::new();
    // The size and the positions are those of the file itself.
    headers.append("Accept-Encoding: identity")?;
    if ask.ranged {
        if end == OPEN_END {
            e.range(&format!("{}-", ask.from))?;
        } else {
            e.range(&format!("{}-{}", ask.from, end.saturating_sub(1)))?;
        }
        if let Some(v) = ask.version.as_ref().filter(|_| !ask.first) {
            headers.append(&format!("If-Range: {v}"))?;
        }
    }
    e.http_headers(headers)?;
    Ok(e)
}

/// Creates the partial file for `name`, under the first name that's free.
fn reserve(dir: &Path, name: &str) -> io::Result<(String, PathBuf, File)> {
    for _ in 0..100 {
        let name = names::unique(dir, name);
        let part = names::partial(dir, &name);
        match File::options().write(true).create_new(true).open(&part) {
            Ok(f) => return Ok((name, part, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// Renames the partial file to `name`, or to `name (1)` and so on if
/// something has taken it since. Never replaces a file.
fn place(part: &Path, dir: &Path, name: &str) -> io::Result<String> {
    let mut to = name.to_string();
    for _ in 0..100 {
        match rename_new(part, &dir.join(&to)) {
            Ok(()) => return Ok(to),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => to = names::unique(dir, name),
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// `rename`, but an error if `to` exists.
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes());
        let (a, b) = (c(from)?, c(to)?);
        // SAFETY: two valid C strings.
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        // Some disks (exFAT, network shares) can't do that in one go.
        if !matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) {
            return Err(e);
        }
    }
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

/// Marks a file as downloaded, so macOS checks a program in it before it
/// first runs, as it does with a browser's downloads.
fn mark_quarantined(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let value = format!("0081;{:x};Utilify;", crate::disk_history::unix_now());
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return;
        };
        // SAFETY: valid C strings, and a buffer with its length.
        let r = unsafe {
            libc::setxattr(
                path.as_ptr(),
                c"com.apple.quarantine".as_ptr(),
                value.as_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        if r != 0 {
            log::debug!("Not marked as downloaded: {}", io::Error::last_os_error());
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = path;
}

fn io_text(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(libc::ENOSPC) => "The disk is full".into(),
        Some(libc::EPERM | libc::EACCES) => {
            "Utilify isn't allowed to write to that folder. Check System Settings, \
             Privacy & Security, Files and Folders"
                .into()
        }
        Some(libc::EROFS) => "That folder is on a read-only disk".into(),
        Some(libc::EFBIG) => "The file is too big for that disk's format".into(),
        Some(libc::ENOENT | libc::ENXIO | libc::ENODEV) => "The download folder is gone".into(),
        _ => format!("Couldn't write the file: {e}"),
    }
}

fn curl_text(e: &curl::Error, host: &str) -> String {
    if e.is_couldnt_resolve_host() {
        format!("Couldn't find {host}")
    } else if e.is_couldnt_connect() {
        format!("Couldn't connect to {host}")
    } else if e.is_operation_timedout() {
        format!("{host} didn't answer")
    } else if e.is_peer_failed_verification() || e.is_ssl_cacert() {
        format!("{host}'s certificate can't be trusted")
    } else if e.is_ssl_connect_error() {
        format!("Couldn't make a secure connection to {host}")
    } else if e.is_too_many_redirects() {
        "The link goes round in circles".into()
    } else if e.is_unsupported_protocol() {
        "The link leads to something that isn't http or https".into()
    } else {
        format!("The connection to {host} broke")
    }
}

/// Writes the list on a thread of its own: it first has the disk take the
/// data the list speaks of, which can take a while. Otherwise a power cut
/// could leave a list that claims bytes the file never got.
struct Saver {
    tx: Option<mpsc::Sender<(Vec<File>, Queue)>>,
    thread: Option<std::thread::JoinHandle<()>>,
    error: Arc<Mutex<Option<String>>>,
}

impl Saver {
    fn new(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel::<(Vec<File>, Queue)>();
        let error = Arc::new(Mutex::new(None));
        let slot = error.clone();
        let thread = std::thread::Builder::new()
            .name("download-list".into())
            .spawn(move || {
                while let Ok(mut next) = rx.recv() {
                    while let Ok(newer) = rx.try_recv() {
                        next = newer;
                    }
                    let (files, queue) = next;
                    for f in &files {
                        // SAFETY: an open file. (`sync_data` would also flush
                        // the drive's own cache, which is far slower.)
                        unsafe { libc::fsync(f.as_raw_fd()) };
                    }
                    let result = serde_json::to_vec_pretty(&queue)
                        .map_err(io::Error::from)
                        .and_then(|json| crate::write_atomic(&path, &json));
                    if let Err(e) = &result {
                        log::warn!("Saving the download list failed: {e}");
                    }
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) =
                        result.err().map(|e| e.to_string());
                }
            });
        Self {
            tx: Some(tx),
            thread: thread.ok(),
            error,
        }
    }

    fn save(&self, files: Vec<File>, queue: Queue) {
        if let Some(tx) = &self.tx {
            let _ = tx.send((files, queue));
        }
    }

    fn error(&self) -> Option<String> {
        self.error.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Waits for what's been sent to be written.
    fn close(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Worker {
    settings: DownloadSettings,
    jobs: Vec<Job>,
    removed: Vec<(Instant, Job)>,
    /// Only while something runs.
    multi: Option<Multi>,
    next_token: usize,
    publish: Box<dyn FnMut(Snapshot) + Send>,
    saver: Option<Saver>,
    /// Something changed that has to be shown and saved now.
    dirty: bool,
    published: Instant,
    saved: Instant,
}

impl Worker {
    fn new(
        settings: DownloadSettings,
        stored: Queue,
        path: Option<PathBuf>,
        publish: Box<dyn FnMut(Snapshot) + Send>,
    ) -> Self {
        let now = Instant::now();
        Self {
            settings,
            jobs: stored.jobs.into_iter().map(Job::from_stored).collect(),
            removed: Vec::new(),
            multi: None,
            next_token: 0,
            publish,
            saver: path.map(Saver::new),
            dirty: true,
            published: now,
            saved: now,
        }
    }

    fn run(mut self, rx: &mpsc::Receiver<Command>) {
        loop {
            let now = Instant::now();
            self.purge(now);
            self.start_next();
            self.transfer(now);
            // One that just ended makes room for the next.
            self.start_next();
            self.settle(now);

            let Some(first) = self.wait(rx) else {
                // The app is gone without saying so.
                self.stop();
                return;
            };
            for c in first
                .into_iter()
                .chain(std::iter::from_fn(|| rx.try_recv().ok()))
            {
                if let Command::Shutdown(done) = c {
                    self.stop();
                    let _ = done.send(());
                    return;
                }
                self.handle(c);
            }
        }
    }

    fn options(&self, job: &Job) -> Options {
        job.own.unwrap_or_else(|| self.settings.options())
    }

    /// Sleeps until a socket, a command or a deadline. `None` once nobody
    /// can send commands any more.
    fn wait(&mut self, rx: &mpsc::Receiver<Command>) -> Option<Option<Command>> {
        let throttled = |j: &Job| j.conns.iter().any(|c| c.sink().throttled);
        let slow = self.jobs.iter().any(throttled);
        if let Some(multi) = &self.multi
            && self.jobs.iter().any(|j| !j.conns.is_empty())
        {
            let t = Duration::from_millis(if slow { 20 } else { 100 });
            let began = Instant::now();
            let ready = multi.wait(&mut [], t);
            // With nothing to watch (looking up a name, or every connection
            // held back) it comes back at once.
            if !matches!(ready, Ok(1..)) && began.elapsed() < Duration::from_millis(1) {
                std::thread::sleep(Duration::from_millis(if slow { 10 } else { 2 }));
            }
            return match rx.try_recv() {
                Ok(c) => Some(Some(c)),
                Err(mpsc::TryRecvError::Empty) => Some(None),
                Err(mpsc::TryRecvError::Disconnected) => None,
            };
        }
        // Waiting to try again, and counting down on screen.
        let running = self.jobs.iter().any(|j| j.state == State::Running);
        let retry = running.then(|| {
            let now = Instant::now();
            self.jobs
                .iter()
                .flat_map(|j| &j.pieces)
                .filter_map(|p| p.retry_at.get())
                .map(|t| t.saturating_duration_since(now))
                .min()
                .unwrap_or_default()
                .clamp(Duration::from_millis(5), PUBLISH_EVERY)
        });
        let purge = self
            .removed
            .iter()
            .map(|(t, _)| UNDO_FOR.saturating_sub(t.elapsed()))
            .min();
        match retry.into_iter().chain(purge).min() {
            None => rx.recv().ok().map(Some),
            Some(t) => match rx.recv_timeout(t) {
                Ok(c) => Some(Some(c)),
                Err(mpsc::RecvTimeoutError::Timeout) => Some(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => None,
            },
        }
    }

    fn handle(&mut self, c: Command) {
        self.dirty = true;
        match c {
            Command::Add(id, add) => {
                let dir = add.dir.clone().unwrap_or_else(|| self.settings.folder());
                self.jobs.push(Job::new(id, add, dir));
            }
            Command::Pause(id) => {
                for j in &mut self.jobs {
                    if id.is_none_or(|id| j.id == id) && j.state.is_active() {
                        j.halt(self.multi.as_ref());
                        j.state = State::Paused;
                    }
                }
            }
            Command::Resume(id) => {
                for j in &mut self.jobs {
                    let wanted = match id {
                        Some(id) => j.id == id && matches!(j.state, State::Paused | State::Failed),
                        None => j.state == State::Paused,
                    };
                    if wanted {
                        j.state = State::Queued;
                        j.error = None;
                    }
                }
            }
            Command::Remove(id) => {
                if let Some(i) = self.jobs.iter().position(|j| j.id == id) {
                    let mut j = self.jobs.remove(i);
                    j.halt(self.multi.as_ref());
                    if j.state == State::Running {
                        j.state = State::Queued;
                    }
                    self.removed.push((Instant::now(), j));
                }
            }
            Command::Restore(id) => {
                if let Some(i) = self.removed.iter().position(|(_, j)| j.id == id) {
                    let (_, j) = self.removed.remove(i);
                    let at = self.jobs.partition_point(|x| x.id < id);
                    self.jobs.insert(at, j);
                }
            }
            Command::ClearDone => self.jobs.retain(|j| j.state != State::Done),
            Command::Settings(s) => self.settings = *s,
            Command::Shutdown(_) => {}
        }
    }

    /// Deletes what was removed too long ago to bring back.
    fn purge(&mut self, now: Instant) {
        self.removed.retain(|(at, j)| {
            let keep = now.saturating_duration_since(*at) < UNDO_FOR;
            if !keep {
                j.delete_partial();
            }
            keep
        });
    }

    /// Fills the free places from the front of the line.
    fn start_next(&mut self) {
        let places = self.settings.options().get(Opt::Files) as usize;
        let running = self
            .jobs
            .iter()
            .filter(|j| j.state == State::Running)
            .count();
        let mut free = places.saturating_sub(running);
        for j in &mut self.jobs {
            if free == 0 {
                break;
            }
            if j.state == State::Queued {
                j.begin();
                if j.state == State::Running {
                    free -= 1;
                }
            }
        }
    }

    fn transfer(&mut self, now: Instant) {
        if !self.jobs.iter().any(|j| j.state == State::Running) {
            // Closes the connections curl keeps for reuse.
            self.multi = None;
            return;
        }
        let multi = self.multi.get_or_insert_with(|| {
            curl::init();
            Multi::new()
        });
        let mut ended = Vec::new();
        if let Err(e) = multi.perform() {
            log::warn!("Downloading: {e}");
        }
        multi.messages(|m| {
            if let (Ok(token), Some(result)) = (m.token(), m.result()) {
                ended.push((token, result));
            }
        });
        let shared = self.settings.options();
        let mut net = Net {
            multi,
            next_token: &mut self.next_token,
            now,
        };
        for (token, result) in ended {
            for j in &mut self.jobs {
                if let Some(i) = j.conns.iter().position(|c| c.token == token) {
                    // Unless another one just brought the file down.
                    if j.state == State::Running {
                        let options = j.own.unwrap_or(shared);
                        j.ended(&mut net, &options, i, result);
                    }
                    break;
                }
            }
        }
        for j in &mut self.jobs {
            if j.state == State::Running {
                let options = j.own.unwrap_or(shared);
                j.step(&mut net, &options);
            }
            if j.state != State::Running && (!j.conns.is_empty() || j.flow.file.borrow().is_some())
            {
                j.halt(Some(net.multi));
            }
            let last = j.meter.0.back().map(|(t, _)| *t);
            if last.is_none_or(|t| now.duration_since(t) >= PUBLISH_EVERY / 2) {
                j.meter.sample(now, j.flow.received.get());
            }
        }
    }

    /// Shows and saves what's due.
    fn settle(&mut self, now: Instant) {
        let done = |j: &&Job| j.state == State::Done;
        while self.jobs.iter().filter(done).count() > KEEP_DONE {
            let oldest = self
                .jobs
                .iter()
                .enumerate()
                .filter(|(_, j)| j.state == State::Done)
                .min_by_key(|(_, j)| j.finished);
            match oldest.map(|(i, _)| i) {
                Some(i) => self.jobs.remove(i),
                None => break,
            };
        }
        for j in &mut self.jobs {
            let now = (j.state, j.known);
            self.dirty |= std::mem::replace(&mut j.settled, now) != now;
        }
        let running = self.jobs.iter().any(|j| j.state == State::Running);
        if self.dirty || (running && now.duration_since(self.saved) >= SAVE_EVERY) {
            self.saved = now;
            self.save();
        }
        if self.dirty || (running && now.duration_since(self.published) >= PUBLISH_EVERY) {
            self.published = now;
            let mut list: Vec<Download> = self
                .jobs
                .iter()
                .map(|j| j.show(&self.options(j), now))
                .collect();
            // Stable: the unfinished stay in the order they were added.
            list.sort_by_key(|d| match d.state {
                State::Done => (1, std::cmp::Reverse(d.finished.unwrap_or(0))),
                _ => (0, std::cmp::Reverse(0)),
            });
            (self.publish)(Snapshot {
                list,
                save_error: self.saver.as_ref().and_then(Saver::error),
            });
        }
        self.dirty = false;
    }

    fn save(&self) {
        let Some(saver) = &self.saver else { return };
        let files = self
            .jobs
            .iter()
            .filter_map(|j| j.flow.file.borrow().as_ref()?.try_clone().ok())
            .collect();
        saver.save(
            files,
            Queue {
                jobs: self.jobs.iter().map(Job::to_stored).collect(),
            },
        );
    }

    fn stop(&mut self) {
        // With the files still open, so their data is on disk before the
        // list is.
        self.save();
        for j in &mut self.jobs {
            j.halt(self.multi.as_ref());
        }
        for (_, j) in &self.removed {
            j.delete_partial();
        }
        if let Some(s) = &mut self.saver {
            s.close();
        }
    }
}

#[cfg(test)]
#[path = "service_tests.rs"]
mod tests;
