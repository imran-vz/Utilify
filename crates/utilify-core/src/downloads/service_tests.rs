//! Whole downloads, from a small HTTP server in the test that can be told
//! to misbehave.

use super::*;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};

/// How the server treats its one file.
#[derive(Clone)]
struct Rules {
    body: Arc<Vec<u8>>,
    etag: String,
    /// Answers ranges with them; else with the whole file.
    ranges: bool,
    /// Says it can, whether or not it does.
    claims_ranges: bool,
    length: bool,
    /// Requests served at once; more get a 503.
    most: usize,
    /// Every answer breaks off after this many bytes, this many times.
    cut: (usize, usize),
    /// Stops sending (but stays connected) after this many bytes, so many
    /// times.
    stall: (usize, usize),
    /// Between chunks of 32 KB.
    pace: Duration,
    status: u32,
    disposition: Option<&'static str>,
}

impl Rules {
    fn new(size: usize) -> Self {
        // Every position has its own value nearby, so misplaced bytes show.
        let body = (0..size)
            .map(|i| (i ^ (i >> 8) ^ (i >> 16)) as u8)
            .collect();
        Self {
            body: Arc::new(body),
            etag: "\"v1\"".into(),
            ranges: true,
            claims_ranges: true,
            length: true,
            most: usize::MAX,
            cut: (0, 0),
            stall: (0, 0),
            pace: Duration::from_millis(2),
            status: 200,
            disposition: None,
        }
    }
}

struct Server {
    port: u16,
    rules: Arc<Mutex<Rules>>,
    now: Arc<AtomicUsize>,
    peak: Arc<AtomicUsize>,
    sent: Arc<AtomicU64>,
    requests: Arc<AtomicUsize>,
}

impl Server {
    fn start(rules: Rules) -> Arc<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let s = Arc::new(Self {
            port: listener.local_addr().unwrap().port(),
            rules: Arc::new(Mutex::new(rules)),
            now: Arc::default(),
            peak: Arc::default(),
            sent: Arc::default(),
            requests: Arc::default(),
        });
        let me = Arc::downgrade(&s);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let Some(s) = me.upgrade() else { return };
                std::thread::spawn(move || while s.answer(&stream).is_ok() {});
            }
        });
        s
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}/{path}", self.port)
    }

    fn change(&self, f: impl FnOnce(&mut Rules)) {
        f(&mut self.rules.lock().unwrap());
    }

    fn body(&self) -> Arc<Vec<u8>> {
        self.rules.lock().unwrap().body.clone()
    }

    fn answer(&self, stream: &TcpStream) -> io::Result<()> {
        let gone = || io::Error::from(io::ErrorKind::UnexpectedEof);
        let mut lines = BufReader::new(stream).lines();
        let first = lines.next().ok_or_else(gone)??;
        let mut range = None;
        let mut if_range = None;
        for line in lines {
            let line = line?;
            let (k, v) = match line.split_once(": ") {
                Some((k, v)) => (k.to_ascii_lowercase(), v.to_string()),
                None if line.is_empty() => break,
                None => continue,
            };
            match k.as_str() {
                "range" => range = v.strip_prefix("bytes=").map(str::to_string),
                "if-range" => if_range = Some(v),
                _ => {}
            }
        }
        let mut out = stream;
        if first.contains("/away") {
            let to = self.url("files/real%20name.bin");
            return write!(
                out,
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n"
            );
        }
        self.requests.fetch_add(1, SeqCst);
        let r = self.rules.lock().unwrap().clone();
        let n = self.now.fetch_add(1, SeqCst) + 1;
        let result = if n > r.most || r.status != 200 {
            let status = if n > r.most { 503 } else { r.status };
            write!(out, "HTTP/1.1 {status} No\r\nContent-Length: 4\r\n\r\nnope")
        } else {
            self.peak.fetch_max(n, SeqCst);
            self.send(
                out,
                &r,
                range.filter(|_| if_range.is_none_or(|v| v == r.etag)),
            )
        };
        self.now.fetch_sub(1, SeqCst);
        result
    }

    fn send(&self, mut out: &TcpStream, r: &Rules, range: Option<String>) -> io::Result<()> {
        let size = r.body.len();
        let mut head = format!("ETag: {}\r\n", r.etag);
        if r.claims_ranges {
            head += "Accept-Ranges: bytes\r\n";
        }
        if let Some(d) = r.disposition {
            head += &format!("Content-Disposition: {d}\r\n");
        }
        let (status, from, to) = match range.filter(|_| r.ranges) {
            Some(range) => {
                let (a, b) = range.split_once('-').unwrap();
                let a: usize = a.parse().unwrap();
                let b = b.parse::<usize>().map_or(size, |b| (b + 1).min(size));
                if a >= size {
                    return write!(
                        out,
                        "HTTP/1.1 416 No\r\nContent-Range: bytes */{size}\r\nContent-Length: 0\r\n\r\n"
                    );
                }
                head += &format!("Content-Range: bytes {a}-{}/{size}\r\n", b - 1);
                (206, a, b)
            }
            None => (200, 0, size),
        };
        if r.length {
            head += &format!("Content-Length: {}\r\n", to - from);
        } else {
            head += "Connection: close\r\n";
        }
        write!(out, "HTTP/1.1 {status} OK\r\n{head}\r\n")?;
        let spend = |pick: fn(&mut Rules) -> &mut (usize, usize)| {
            let mut rules = self.rules.lock().unwrap();
            let left = pick(&mut rules);
            let on = left.0 > 0;
            left.0 = left.0.saturating_sub(1);
            on.then_some(left.1)
        };
        let cut = spend(|r| &mut r.cut).unwrap_or(usize::MAX);
        let stall = spend(|r| &mut r.stall).unwrap_or(usize::MAX);
        let mut sent = 0;
        for chunk in r.body[from..to].chunks(32 * 1024) {
            if sent >= cut {
                let _ = out.shutdown(std::net::Shutdown::Both);
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            if sent >= stall {
                std::thread::sleep(Duration::from_secs(20));
            }
            out.write_all(chunk)?;
            sent += chunk.len();
            self.sent.fetch_add(chunk.len() as u64, SeqCst);
            std::thread::sleep(r.pace);
        }
        if !r.length {
            let _ = out.shutdown(std::net::Shutdown::Both);
            return Err(io::ErrorKind::ConnectionReset.into());
        }
        Ok(())
    }
}

/// A download service on a folder of its own.
struct Rig {
    dir: tempfile::TempDir,
    service: DownloadService,
    rx: mpsc::Receiver<Snapshot>,
    last: Snapshot,
}

fn settings(dir: &Path, options: Options) -> DownloadSettings {
    DownloadSettings {
        preset: "T".into(),
        presets: vec![super::super::Preset {
            name: "T".into(),
            options,
        }],
        dir: Some(dir.to_path_buf()),
        ..DownloadSettings::default()
    }
}

const OPTIONS: Options = Options {
    connections: 6,
    min_split: 1,
    files: 3,
    limit: 0,
    tries: 3,
    timeout: 10,
};

impl Rig {
    fn new(options: Options) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (service, rx) = Self::spawn(dir.path(), options);
        Self {
            dir,
            service,
            rx,
            last: Snapshot::default(),
        }
    }

    fn spawn(dir: &Path, options: Options) -> (DownloadService, mpsc::Receiver<Snapshot>) {
        let (tx, rx) = mpsc::channel();
        let service = DownloadService::spawn(
            settings(dir, options),
            Some(dir.join("data/queue.json")),
            move |s| {
                let _ = tx.send(s);
            },
        );
        (service, rx)
    }

    /// Quits and starts again on the same list.
    fn relaunch(&mut self) {
        assert!(self.service.shutdown(Duration::from_secs(5)));
        (self.service, self.rx) = Self::spawn(self.dir.path(), OPTIONS);
    }

    fn add(&mut self, url: String) -> u64 {
        self.service.add(Add {
            url,
            ..Add::default()
        })
    }

    /// Waits until the list looks like `ok`.
    fn until(&mut self, what: &str, ok: impl Fn(&Snapshot) -> bool) -> &Snapshot {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            match self
                .rx
                .recv_timeout(end.saturating_duration_since(Instant::now()))
            {
                Ok(s) => {
                    self.last = s;
                    if ok(&self.last) {
                        return &self.last;
                    }
                }
                Err(_) => panic!("never {what}: {:#?}", self.last),
            }
        }
    }

    fn ends(&mut self, id: u64) -> Download {
        let over = |s: &Snapshot| {
            s.get(id)
                .is_some_and(|d| matches!(d.state, State::Done | State::Failed))
        };
        self.until("ended", over).get(id).unwrap().clone()
    }

    fn succeeds(&mut self, id: u64, server: &Server) -> Download {
        let d = self.ends(id);
        assert_eq!((d.state, &d.error), (State::Done, &None));
        let got = std::fs::read(d.path()).unwrap();
        assert!(got == *server.body(), "{} bytes, not the same", got.len());
        assert_eq!(d.size, Some(got.len() as u64));
        assert_eq!(self.partials(), 0);
        d
    }

    fn partials(&self) -> usize {
        std::fs::read_dir(self.dir.path())
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(names::PARTIAL)
            })
            .count()
    }
}

#[test]
fn a_file_comes_over_several_connections() {
    let server = Server::start(Rules::new(9_000_000));
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("files/big%20one.bin?x=1"));
    let d = rig.succeeds(id, &server);
    assert_eq!(d.name, "big one.bin");
    let peak = server.peak.load(SeqCst);
    assert!((4..=7).contains(&peak), "{peak} connections");
    // Little was sent twice, and nothing is left open.
    assert!(server.sent.load(SeqCst) < 13_000_000);
    assert_eq!(d.connections, 0);
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/xattr")
            .args(["-p", "com.apple.quarantine"])
            .arg(d.path())
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("0081;"));
    }
}

#[test]
fn servers_without_ranges_or_sizes_still_work() {
    let mut rules = Rules::new(3_000_000);
    rules.ranges = false;
    rules.claims_ranges = false;
    let server = Server::start(rules.clone());
    rules.length = false;
    let unsized_server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let a = rig.add(server.url("a"));
    let b = rig.add(unsized_server.url("b"));
    rig.until("noted", |s| {
        s.get(a).and_then(|d| d.note.as_deref()) == Some("This server only allows one connection")
    });
    // In either order.
    let over = |s: &Snapshot| {
        [a, b]
            .iter()
            .all(|i| s.get(*i).unwrap().state == State::Done)
    };
    let s = rig.until("done", over).clone();
    for (id, server) in [(a, &server), (b, &unsized_server)] {
        let d = s.get(id).unwrap();
        assert!(std::fs::read(d.path()).unwrap() == *server.body());
        assert_eq!((d.size, d.done), (Some(3_000_000), 3_000_000));
        assert_eq!(server.peak.load(SeqCst), 1);
    }
}

#[test]
fn a_server_that_only_claims_ranges() {
    let mut rules = Rules::new(5_000_000);
    rules.ranges = false;
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.succeeds(id, &server);
}

#[test]
fn empty_files() {
    let server = Server::start(Rules::new(0));
    let mut rules = Rules::new(0);
    rules.ranges = false;
    let plain = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.succeeds(id, &server);
    let id = rig.add(plain.url("b"));
    rig.succeeds(id, &plain);
}

#[test]
fn a_server_that_turns_connections_away() {
    let mut rules = Rules::new(8_000_000);
    rules.most = 2;
    rules.pace = Duration::from_millis(8);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.until("noted", |s| {
        let note = s.get(id).and_then(|d| d.note.as_deref());
        note.is_some_and(|n| n.contains("turned away"))
    });
    rig.succeeds(id, &server);
    assert_eq!(server.peak.load(SeqCst), 2);
    // It doesn't keep knocking.
    assert!(server.requests.load(SeqCst) < 20);
}

#[test]
fn broken_and_silent_connections_are_replaced() {
    let mut rules = Rules::new(6_000_000);
    rules.cut = (4, 300_000);
    rules.stall = (2, 200_000);
    let server = Server::start(rules);
    let mut rig = Rig::new(Options {
        timeout: 1,
        ..OPTIONS
    });
    let id = rig.add(server.url("a"));
    rig.succeeds(id, &server);
}

#[test]
fn a_broken_connection_without_ranges_starts_over() {
    let mut rules = Rules::new(2_000_000);
    rules.ranges = false;
    rules.claims_ranges = false;
    rules.cut = (1, 1_000_000);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.until("retrying", |s| {
        let note = s.get(id).and_then(|d| d.note.as_deref());
        note.is_some_and(|n| n.contains("Trying again in"))
    });
    rig.succeeds(id, &server);
    assert_eq!(server.requests.load(SeqCst), 2);
}

#[test]
fn a_paused_download_goes_on_after_a_relaunch() {
    let mut rules = Rules::new(8_000_000);
    rules.pace = Duration::from_millis(40);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a.bin"));
    let half = |s: &Snapshot| s.get(id).is_some_and(|d| d.done > 2_500_000);
    rig.until("under way", half);
    rig.service.pause(Some(id));
    let paused = |s: &Snapshot| s.get(id).is_some_and(|d| d.state == State::Paused);
    let before = rig.until("paused", paused).get(id).unwrap().clone();
    assert_eq!((before.connections, before.rate), (0, 0.0));
    assert!(before.pieces.len() > 1);

    rig.relaunch();
    let after = rig.until("back", paused).get(id).unwrap().clone();
    assert_eq!((after.done, after.pieces), (before.done, before.pieces));
    // One that was running carries on by itself.
    server.change(|r| r.pace = Duration::from_millis(30));
    rig.service.resume(None);
    rig.until("running", |s| s.get(id).unwrap().done > before.done);
    rig.relaunch();
    rig.succeeds(id, &server);
    assert!(
        server.sent.load(SeqCst) < 12_000_000,
        "{}",
        server.sent.load(SeqCst)
    );
}

#[test]
fn a_file_that_changed_starts_over() {
    let mut rules = Rules::new(6_000_000);
    rules.pace = Duration::from_millis(40);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.until("under way", |s| {
        s.get(id).is_some_and(|d| d.done > 2_000_000)
    });
    rig.service.pause(None);
    rig.until("paused", |s| s.get(id).unwrap().state == State::Paused);
    server.change(|r| {
        r.etag = "\"v2\"".into();
        r.body = Arc::new(vec![7; 5_000_000]);
        r.pace = Duration::ZERO;
    });
    rig.service.resume(Some(id));
    rig.succeeds(id, &server);
}

#[test]
fn failures_say_why_and_can_be_tried_again() {
    let mut rules = Rules::new(100_000);
    rules.status = 404;
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    let d = rig.ends(id);
    assert_eq!(d.error.as_deref(), Some("The file isn't there (404)"));
    assert_eq!(server.requests.load(SeqCst), 1, "no use asking again");
    assert_eq!(rig.partials(), 0);

    // This one is worth another try, but not for ever.
    server.change(|r| r.status = 500);
    let patient = rig.service.add(Add {
        url: server.url("b"),
        options: Some(Options {
            tries: 2,
            ..OPTIONS
        }),
        ..Add::default()
    });
    let d = rig.ends(patient);
    assert_eq!(d.error.as_deref(), Some("The server has a problem (500)"));
    assert_eq!(server.requests.load(SeqCst), 3);

    server.change(|r| r.status = 200);
    rig.service.resume(Some(id));
    rig.until("running again", |s| s.get(id).unwrap().error.is_none());
    rig.succeeds(id, &server);

    // Nobody there at all.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let id = rig.service.add(Add {
        url: format!("http://127.0.0.1:{port}/x"),
        options: Some(Options {
            tries: 1,
            ..OPTIONS
        }),
        ..Add::default()
    });
    let d = rig.ends(id);
    assert_eq!(d.error.as_deref(), Some("Couldn't connect to 127.0.0.1"));
}

#[test]
fn the_speed_limit_holds() {
    let mut rules = Rules::new(3_000_000);
    rules.pace = Duration::ZERO;
    let server = Server::start(rules);
    let mut rig = Rig::new(Options {
        limit: 2_000,
        ..OPTIONS
    });
    let began = Instant::now();
    let id = rig.add(server.url("a"));
    rig.succeeds(id, &server);
    let took = began.elapsed().as_secs_f64();
    assert!((1.2..4.0).contains(&took), "{took} s");
}

#[test]
fn files_wait_for_their_turn() {
    let mut rules = Rules::new(1_500_000);
    rules.pace = Duration::from_millis(5);
    let server = Server::start(rules);
    let mut rig = Rig::new(Options {
        files: 1,
        ..OPTIONS
    });
    let ids: Vec<u64> = (0..3).map(|_| rig.add(server.url("same.bin"))).collect();
    let mut most = 0;
    let end = Instant::now() + Duration::from_secs(20);
    while rig.last.count(State::Done) < 3 {
        assert!(Instant::now() < end, "{:#?}", rig.last);
        rig.last = rig.rx.recv_timeout(Duration::from_secs(5)).unwrap();
        most = most.max(rig.last.count(State::Running));
    }
    assert_eq!(most, 1);
    // Each kept its own file.
    let mut names: Vec<String> = ids
        .iter()
        .map(|i| rig.last.get(*i).unwrap().name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["same (1).bin", "same (2).bin", "same.bin"]);
    for n in &names {
        assert!(std::fs::read(rig.dir.path().join(n)).unwrap() == *server.body());
    }
    rig.service.clear_done();
    rig.until("cleared", |s| s.list.is_empty());
}

#[test]
fn a_removed_download_can_come_back_until_it_is_deleted() {
    let mut rules = Rules::new(4_000_000);
    rules.pace = Duration::from_millis(40);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.until("under way", |s| s.get(id).is_some_and(|d| d.done > 500_000));
    rig.service.remove(id);
    rig.until("removed", |s| s.list.is_empty());
    assert_eq!(rig.partials(), 1);
    rig.service.restore(id);
    rig.succeeds(id, &server);

    let id = rig.add(server.url("b"));
    rig.until("under way", |s| s.get(id).is_some_and(|d| d.done > 100_000));
    rig.service.remove(id);
    rig.relaunch();
    rig.until("gone", |s| s.get(id).is_none());
    assert_eq!(rig.partials(), 0);
}

#[test]
fn the_name_comes_from_the_server() {
    let server = Server::start(Rules::new(10_000));
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("away"));
    assert_eq!(rig.succeeds(id, &server).name, "real name.bin");
    server.change(|r| r.disposition = Some("attachment; filename=\"../report.pdf\""));
    let id = rig.add(server.url("download?id=7"));
    assert_eq!(rig.succeeds(id, &server).name, "report.pdf");
    let id = rig.service.add(Add {
        url: server.url("x"),
        name: Some("mine.pdf".into()),
        dir: Some(rig.dir.path().join("new/folder")),
        ..Add::default()
    });
    let d = rig.succeeds(id, &server);
    assert!(d.path().ends_with("new/folder/mine.pdf"));
}

#[test]
fn options_change_while_it_runs() {
    let mut rules = Rules::new(12_000_000);
    rules.pace = Duration::from_millis(12);
    let server = Server::start(rules);
    let mut rig = Rig::new(OPTIONS);
    let id = rig.add(server.url("a"));
    rig.until("at six", |s| s.get(id).is_some_and(|d| d.connections == 6));
    let dir = rig.dir.path().to_path_buf();
    let with = |connections| {
        settings(
            &dir,
            Options {
                connections,
                ..OPTIONS
            },
        )
    };
    rig.service.set_settings(with(2));
    rig.until("at two", |s| s.get(id).unwrap().connections == 2);
    rig.service.set_settings(with(9));
    rig.until("at nine", |s| s.get(id).unwrap().connections == 9);
    server.change(|r| r.pace = Duration::ZERO);
    rig.succeeds(id, &server);
}

#[test]
fn a_damaged_list_does_not_leave_holes() {
    let stored = |pieces| Stored {
        pieces,
        size: Some(100),
        state: State::Running,
        ..Job::new(1, Add::default(), "/tmp".into()).to_stored()
    };
    let good = Job::from_stored(stored(vec![(0, 10, Some(50)), (50, 50, Some(100))]));
    assert!(good.known && good.state == State::Queued);
    for bad in [
        vec![(0, 10, Some(40)), (50, 50, Some(100))],
        vec![(0, 60, Some(50)), (50, 50, Some(100))],
        vec![(0, 10, Some(50))],
        vec![(10, 10, Some(100))],
    ] {
        let j = Job::from_stored(stored(bad));
        assert!(!j.known && j.pieces.is_empty());
    }
}
