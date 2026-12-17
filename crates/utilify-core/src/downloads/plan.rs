//! The parts of a download that need no network: cutting a file into
//! pieces, and reading what a server's answer means for the piece it was
//! asked for.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A piece with no known end: the first request, before the server has said
/// how big the file is.
pub const OPEN_END: u64 = u64::MAX;

/// One piece of the file. Shared between the plan and the connection that
/// fetches it: the connection moves `pos`, and the plan may pull `end` in
/// to give the rest to another connection.
#[derive(Debug)]
pub struct Piece {
    pub start: u64,
    pub pos: Cell<u64>,
    pub end: Cell<u64>,
    /// A connection is on it.
    pub busy: Cell<bool>,
    /// Failed attempts in a row.
    pub fails: Cell<u32>,
    /// Not before this, after a failure.
    pub retry_at: Cell<Option<Instant>>,
}

impl Piece {
    pub fn new(start: u64, pos: u64, end: u64) -> Rc<Self> {
        Rc::new(Self {
            start,
            pos: Cell::new(pos),
            end: Cell::new(end),
            busy: Cell::new(false),
            fails: Cell::new(0),
            retry_at: Cell::new(None),
        })
    }

    pub fn left(&self) -> u64 {
        self.end.get().saturating_sub(self.pos.get())
    }

    pub fn is_done(&self) -> bool {
        self.left() == 0
    }

    pub fn is_ready(&self, now: Instant) -> bool {
        !self.busy.get() && !self.is_done() && self.retry_at.get().is_none_or(|t| t <= now)
    }
}

/// Finds work for one more connection: a piece nobody is on, or else half
/// of the one with the most left, unless that would leave pieces smaller
/// than `min_split`.
pub fn next_piece(pieces: &mut Vec<Rc<Piece>>, min_split: u64, now: Instant) -> Option<Rc<Piece>> {
    if let Some(p) = pieces.iter().find(|p| p.is_ready(now)) {
        return Some(p.clone());
    }
    // One waiting to be tried again isn't cut up: whatever is wrong with it
    // would only happen to more of them.
    let i = (0..pieces.len())
        .filter(|&i| pieces[i].busy.get() && pieces[i].end.get() != OPEN_END)
        .max_by_key(|&i| pieces[i].left())?;
    let p = &pieces[i];
    if p.left() < min_split.max(1).saturating_mul(2) {
        return None;
    }
    let (middle, end) = (p.pos.get() + p.left().div_ceil(2), p.end.get());
    p.end.set(middle);
    let half = Piece::new(middle, middle, end);
    pieces.insert(i + 1, half.clone());
    Some(half)
}

/// Cuts a lone, just started piece into up to `n` equal ones, so that the
/// connections that open next all get the same share.
pub fn cut_evenly(pieces: &mut Vec<Rc<Piece>>, n: u32, min_split: u64) {
    let [only] = pieces.as_slice() else { return };
    let (from, end, left) = (only.pos.get(), only.end.get(), only.left());
    if end == OPEN_END {
        return;
    }
    let n = u64::from(n).min(left / min_split.max(1));
    if n < 2 {
        return;
    }
    let at = |i: u64| from + (u128::from(left) * u128::from(i) / u128::from(n)) as u64;
    only.end.set(at(1));
    pieces.extend((1..n).map(|i| Piece::new(at(i), at(i), at(i + 1))));
}

/// What's in, as (start, end) with neighbours joined.
pub fn ranges(pieces: &[Rc<Piece>]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    for p in pieces {
        let (a, b) = (p.start, p.pos.get());
        match out.last_mut() {
            _ if b <= a => {}
            Some(last) if last.1 == a => last.1 = b,
            _ => out.push((a, b)),
        }
    }
    out
}

/// The headers of one answer. Cleared at each status line, so after
/// redirects it holds the last one's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Head {
    pub status: u32,
    pub length: Option<u64>,
    /// `Content-Range`: the first byte (none in a 416) and the whole size.
    pub range: Option<(Option<u64>, Option<u64>)>,
    pub accepts_ranges: bool,
    pub etag: Option<String>,
    pub modified: Option<String>,
    pub disposition: Option<String>,
    pub retry_after: Option<u64>,
}

impl Head {
    /// Feeds one header line.
    pub fn line(&mut self, raw: &[u8]) {
        let line = String::from_utf8_lossy(raw);
        let line = line.trim();
        if line.starts_with("HTTP/") {
            let status = line.split_whitespace().nth(1);
            *self = Head {
                status: status.and_then(|s| s.parse().ok()).unwrap_or(0),
                ..Head::default()
            };
            return;
        }
        let Some((key, value)) = line.split_once(':') else {
            return;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "content-length" => self.length = value.parse().ok(),
            "content-range" => self.range = content_range(value),
            "accept-ranges" => self.accepts_ranges = value.eq_ignore_ascii_case("bytes"),
            "etag" => self.etag = Some(value.to_string()),
            "last-modified" => self.modified = Some(value.to_string()),
            "content-disposition" => self.disposition = Some(value.to_string()),
            "retry-after" => self.retry_after = value.parse().ok(),
            _ => {}
        }
    }

    /// What to send as `If-Range`: the version this answer is of. A weak
    /// ETag isn't allowed there.
    pub fn version(&self) -> Option<String> {
        self.etag
            .clone()
            .filter(|t| t.starts_with('"'))
            .or_else(|| self.modified.clone())
    }
}

/// `bytes 0-99/1234`, `bytes 0-99/*`, `bytes */1234`.
fn content_range(value: &str) -> Option<(Option<u64>, Option<u64>)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let from = match span.trim() {
        "*" => None,
        s => Some(s.split_once('-')?.0.trim().parse().ok()?),
    };
    Some((from, total.trim().parse().ok()))
}

/// What a request was after.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub from: u64,
    /// It asked for a range at all.
    pub ranged: bool,
    /// Nothing was known about the file yet.
    pub first: bool,
    /// The size and version the download has settled on.
    pub size: Option<u64>,
    pub version: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The bytes asked for: take them.
    Take,
    /// The whole file instead of a piece: this server doesn't do ranges.
    NoRanges,
    /// A range that can't be had, on a file nothing is known about yet:
    /// ask again without one.
    AskPlain,
    /// The file is empty.
    Empty,
    /// It isn't the file this download started with.
    Changed,
    /// No.
    Refused {
        why: String,
        /// Asking again later could work.
        again: bool,
        after: Option<Duration>,
    },
}

/// The longest wait a server may ask for.
const MAX_WAIT: Duration = Duration::from_secs(120);

pub fn judge(head: &Head, ask: &Ask) -> Verdict {
    let same_version = match (&ask.version, head.version()) {
        (Some(a), Some(b)) => *a == b,
        _ => true,
    };
    match head.status {
        206 => {
            let Some((from, total)) = head.range else {
                // Several ranges at once, or nonsense.
                return Verdict::NoRanges;
            };
            if from != Some(ask.from) {
                return Verdict::NoRanges;
            }
            let same_size = match (ask.size, total) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            if ask.first || (same_size && same_version) {
                Verdict::Take
            } else {
                Verdict::Changed
            }
        }
        200 | 203 if ask.first || !ask.ranged => Verdict::Take,
        200 | 203 => {
            let same_size = match (ask.size, head.length) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            };
            if same_size && same_version {
                Verdict::NoRanges
            } else {
                Verdict::Changed
            }
        }
        204 | 205 if ask.first => Verdict::Empty,
        416 if ask.first => match head.range {
            Some((_, Some(0))) => Verdict::Empty,
            _ => Verdict::AskPlain,
        },
        416 => Verdict::Changed,
        status => {
            let (why, again) = match status {
                401 | 403 => (
                    format!(
                        "The server refused ({status}). The link may need a login or have expired"
                    ),
                    false,
                ),
                404 | 410 => (format!("The file isn't there ({status})"), false),
                408 => ("The server gave up waiting (408)".into(), true),
                429 => ("Too many requests (429)".into(), true),
                500..=599 => (format!("The server has a problem ({status})"), true),
                0 => ("The server's answer made no sense".into(), true),
                _ => (
                    format!("Unexpected answer from the server ({status})"),
                    false,
                ),
            };
            Verdict::Refused {
                why,
                again,
                after: head
                    .retry_after
                    .map(|s| Duration::from_secs(s).min(MAX_WAIT)),
            }
        }
    }
}

/// How long to wait after `fails` failures in a row: 1, 2, 4… up to 30 s.
pub fn backoff(fails: u32) -> Duration {
    Duration::from_secs((1u64 << fails.saturating_sub(1).min(5)).min(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn head(lines: &[&str]) -> Head {
        let mut h = Head::default();
        for l in lines {
            h.line(format!("{l}\r\n").as_bytes());
        }
        h
    }

    fn spans(pieces: &[Rc<Piece>]) -> Vec<(u64, u64)> {
        pieces.iter().map(|p| (p.start, p.end.get())).collect()
    }

    #[test]
    fn a_file_is_cut_evenly_then_by_halves() {
        let now = Instant::now();
        let mut p = vec![Piece::new(0, 0, 100)];
        cut_evenly(&mut p, 4, 10);
        assert_eq!(spans(&p), [(0, 25), (25, 50), (50, 75), (75, 100)]);
        // No smaller than asked.
        let mut q = vec![Piece::new(0, 0, 100)];
        cut_evenly(&mut q, 16, 40);
        assert_eq!(spans(&q), [(0, 50), (50, 100)]);
        let mut r = vec![Piece::new(0, 0, 100)];
        cut_evenly(&mut r, 16, 60);
        assert_eq!(spans(&r), [(0, 100)]);

        // Idle pieces go first, in order.
        p[0].busy.set(true);
        let next = next_piece(&mut p, 10, now).unwrap();
        assert_eq!(next.start, 25);
        for x in &p {
            x.busy.set(true);
        }
        // Then half of whatever has the most left.
        p[0].pos.set(20);
        p[1].pos.set(27);
        p[2].pos.set(60);
        p[3].pos.set(90);
        let half = next_piece(&mut p, 10, now).unwrap();
        assert_eq!((half.start, half.end.get()), (39, 50));
        assert_eq!(p[1].end.get(), 39);
        half.busy.set(true);
        // Nothing left worth cutting.
        assert!(next_piece(&mut p, 10, now).is_none());
        // Still the whole file, in order.
        assert!(p.windows(2).all(|w| w[0].end.get() == w[1].start));
    }

    #[test]
    fn a_failed_piece_waits_and_is_not_cut() {
        let now = Instant::now();
        let mut p = vec![Piece::new(0, 0, 1000)];
        p[0].retry_at.set(Some(now + Duration::from_secs(5)));
        assert!(next_piece(&mut p, 1, now).is_none());
        assert!(next_piece(&mut p, 1, now + Duration::from_secs(5)).is_some());
        // Nor is one whose size isn't known.
        let mut open = vec![Piece::new(0, 0, OPEN_END)];
        open[0].busy.set(true);
        assert!(next_piece(&mut open, 1, now).is_none());
        assert_eq!(backoff(1), Duration::from_secs(1));
        assert_eq!(backoff(4), Duration::from_secs(8));
        assert_eq!(backoff(40), Duration::from_secs(30));
    }

    #[test]
    fn what_is_in_is_joined_up() {
        let p = [
            Piece::new(0, 10, 10),
            Piece::new(10, 15, 20),
            Piece::new(20, 20, 30),
            Piece::new(30, 31, 40),
        ];
        assert_eq!(ranges(&p), [(0, 15), (30, 31)]);
    }

    #[test]
    fn headers_are_read_from_the_last_answer() {
        let h = head(&[
            "HTTP/1.1 302 Found",
            "Content-Length: 5",
            "ETag: \"old\"",
            "",
            "HTTP/1.1 206 Partial Content",
            "content-range: bytes 10-99/100",
            "Last-Modified: Mon",
            "ETag: W/\"weak\"",
            "Accept-Ranges: bytes",
        ]);
        assert_eq!((h.status, h.length), (206, None));
        assert_eq!(h.range, Some((Some(10), Some(100))));
        assert_eq!(h.version().as_deref(), Some("Mon"), "not the weak ETag");
        assert_eq!(content_range("bytes */0"), Some((None, Some(0))));
        assert_eq!(content_range("bytes 0-5/*"), Some((Some(0), None)));
        assert_eq!(content_range("lines 1-2/3"), None);
    }

    #[test]
    fn answers_to_the_first_request() {
        let ask = Ask {
            ranged: true,
            first: true,
            ..Ask::default()
        };
        let v = |lines: &[&str]| judge(&head(lines), &ask);
        assert_eq!(
            v(&["HTTP/1.1 206 x", "Content-Range: bytes 0-9/10"]),
            Verdict::Take
        );
        assert_eq!(v(&["HTTP/1.1 200 OK"]), Verdict::Take);
        assert_eq!(
            v(&["HTTP/1.1 416 x", "Content-Range: bytes */0"]),
            Verdict::Empty
        );
        assert_eq!(v(&["HTTP/1.1 416 x"]), Verdict::AskPlain);
        assert!(matches!(
            v(&["HTTP/1.1 404 x"]),
            Verdict::Refused { again: false, .. }
        ));
        assert!(matches!(
            v(&["HTTP/1.1 503 x", "Retry-After: 9000"]),
            Verdict::Refused {
                again: true,
                after: Some(MAX_WAIT),
                ..
            }
        ));
    }

    #[test]
    fn answers_to_later_requests() {
        let ask = Ask {
            from: 50,
            ranged: true,
            first: false,
            size: Some(100),
            version: Some("\"a\"".into()),
        };
        let v = |lines: &[&str]| judge(&head(lines), &ask);
        let ok = "HTTP/1.1 206 x";
        assert_eq!(
            v(&[ok, "Content-Range: bytes 50-99/100", "ETag: \"a\""]),
            Verdict::Take
        );
        assert_eq!(
            v(&[ok, "Content-Range: bytes 50-99/100", "ETag: \"b\""]),
            Verdict::Changed
        );
        assert_eq!(v(&[ok, "Content-Range: bytes 50-98/99"]), Verdict::Changed);
        // The wrong bytes are never written.
        assert_eq!(v(&[ok, "Content-Range: bytes 0-99/100"]), Verdict::NoRanges);
        assert_eq!(v(&[ok]), Verdict::NoRanges);
        let whole = "HTTP/1.1 200 OK";
        assert_eq!(v(&[whole, "Content-Length: 100"]), Verdict::NoRanges);
        assert_eq!(v(&[whole, "Content-Length: 7"]), Verdict::Changed);
        assert_eq!(v(&[whole, "ETag: \"b\""]), Verdict::Changed);
        assert_eq!(v(&["HTTP/1.1 416 x"]), Verdict::Changed);
    }
}
