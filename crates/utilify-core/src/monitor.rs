//! One sampling tick: network rates, disk usage, rolling history and session
//! totals.

use crate::disk::{self, DiskUsage};
use crate::history::{History, RatePoint};
use crate::net::{self, InterfaceCounters, NetMeter, NetRates};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Disk usage changes slowly; checking it every tick is wasted work.
pub const DISK_REFRESH: Duration = Duration::from_secs(10);
/// Finder's figure is read again when the file system's own free count has
/// moved this much since the last read (16 MiB), or after this long anyway
/// (purgeable space can change without it).
const DISK_MOVED: u64 = 16 << 20;
const DISK_REREAD: Duration = Duration::from_secs(120);

/// Samples kept for the deck's graphs. The widest (the network graph
/// zoomed) shows 133; with fewer kept it never filled, and kept a dotted
/// gap down its left side for good.
pub const HISTORY_LEN: usize = 150;

pub struct Monitor {
    meter: NetMeter,
    history: History,
    rates: NetRates,
    disk: Option<DiskUsage>,
    disk_read_at: Option<Instant>,
    /// A re-read running on its own thread (see [`Monitor::tick`]).
    disk_reading: Option<mpsc::Receiver<Option<DiskUsage>>>,
    /// The file system's free count at Finder's last read, and when that
    /// was.
    disk_quick: Option<(u64, Instant)>,
    session_down: u64,
    session_up: u64,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new(HISTORY_LEN)
    }
}

impl Monitor {
    pub fn new(history_len: usize) -> Self {
        Self {
            meter: NetMeter::new(),
            history: History::new(history_len),
            rates: NetRates::default(),
            disk: None,
            disk_read_at: None,
            disk_reading: None,
            disk_quick: None,
            session_down: 0,
            session_up: 0,
        }
    }

    /// Read the OS counters and advance one tick.
    ///
    /// Finder's free-space figure takes about 10 ms to work out, so only the
    /// first disk read (which the storage bar waits for) happens here; later
    /// ones run on a thread of their own and land on the next tick, and only
    /// when a cheap look at the file system says the space has moved.
    pub fn tick(&mut self, now: Instant) {
        let ifaces = net::read_interfaces().unwrap_or_else(|e| {
            log::warn!("Reading interface counters failed: {e}");
            Vec::new()
        });
        if self.disk_read_at.is_none() {
            self.disk_quick = disk::quick_free_root().map(|f| (f, now));
            return self.tick_with(now, &ifaces, disk::read_root);
        }
        if let Some(rx) = &self.disk_reading {
            match rx.try_recv() {
                Ok(d) => {
                    self.disk = d.or(self.disk);
                    self.disk_reading = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.disk_reading = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.disk_stale(now) && self.disk_reading.is_none() && self.disk_moved(now) {
            let (tx, rx) = mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("disk".into())
                .spawn(move || {
                    let _ = tx.send(disk::read_root());
                });
            match spawned {
                Ok(_) => self.disk_reading = Some(rx),
                Err(e) => log::warn!("Starting the disk read failed: {e}"),
            }
        }
        self.tick_with(now, &ifaces, || None);
    }

    /// Whether Finder's figure is worth reading again; remembers the free
    /// count when it is.
    fn disk_moved(&mut self, now: Instant) -> bool {
        let free = disk::quick_free_root();
        let moved = match (free, self.disk_quick) {
            (Some(free), Some((was, at))) => {
                free.abs_diff(was) >= DISK_MOVED || now.saturating_duration_since(at) >= DISK_REREAD
            }
            _ => true,
        };
        if moved {
            self.disk_quick = free.map(|f| (f, now));
        }
        moved
    }

    fn disk_stale(&self, now: Instant) -> bool {
        self.disk_read_at
            .is_none_or(|t| now.saturating_duration_since(t) >= DISK_REFRESH)
    }

    /// Advance one tick from given readings (`read_disk` is called only when
    /// the cached value is stale).
    pub fn tick_with(
        &mut self,
        now: Instant,
        ifaces: &[InterfaceCounters],
        read_disk: impl FnOnce() -> Option<DiskUsage>,
    ) {
        let first = self.disk_read_at.is_none();
        let rates = self.meter.sample(now, ifaces);
        // The first sample is only a baseline: no point to plot yet.
        if !first {
            self.history.push(RatePoint {
                down: rates.down,
                up: rates.up,
            });
            self.session_down += rates.down_bytes;
            self.session_up += rates.up_bytes;
        }
        self.rates = rates;

        if self.disk_stale(now) {
            if let Some(d) = read_disk() {
                self.disk = Some(d);
            }
            self.disk_read_at = Some(now);
        }
    }

    pub fn rates(&self) -> &NetRates {
        &self.rates
    }

    pub fn disk(&self) -> Option<DiskUsage> {
        self.disk
    }

    pub fn history(&self) -> &History {
        &self.history
    }

    /// Bytes (received, sent) since the app started.
    pub fn session_totals(&self) -> (u64, u64) {
        (self.session_down, self.session_up)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn en0(rx: u64, tx: u64) -> Vec<InterfaceCounters> {
        vec![InterfaceCounters {
            name: "en0".into(),
            up: true,
            running: true,
            loopback: false,
            rx_bytes: rx,
            tx_bytes: tx,
            baudrate: 0,
        }]
    }

    fn disk(available: u64) -> Option<DiskUsage> {
        Some(DiskUsage {
            total: 100,
            available,
        })
    }

    #[test]
    fn accumulates_history_and_session_totals() {
        let mut m = Monitor::new(10);
        let t0 = Instant::now();
        m.tick_with(t0, &en0(1_000, 1_000), || disk(40));
        assert!(m.history().is_empty());
        m.tick_with(t0 + Duration::from_secs(1), &en0(3_000, 1_500), || disk(40));
        m.tick_with(t0 + Duration::from_secs(2), &en0(4_000, 1_500), || disk(40));
        assert_eq!(m.history().len(), 2);
        assert_eq!(m.rates().down, 1_000.0);
        assert_eq!(m.session_totals(), (3_000, 500));
    }

    #[test]
    fn disk_is_reread_only_when_stale() {
        let mut m = Monitor::new(10);
        let t0 = Instant::now();
        m.tick_with(t0, &[], || disk(40));
        m.tick_with(t0 + Duration::from_secs(1), &[], || panic!("read too soon"));
        assert_eq!(m.disk().unwrap().available, 40);
        m.tick_with(t0 + DISK_REFRESH, &[], || disk(30));
        assert_eq!(m.disk().unwrap().available, 30);
        // A failed read keeps the last good value.
        m.tick_with(t0 + DISK_REFRESH * 2, &[], || None);
        assert_eq!(m.disk().unwrap().available, 30);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rereads_the_disk_in_the_background() {
        let mut m = Monitor::new(10);
        let t0 = Instant::now();
        m.tick(t0);
        let first = m.disk().expect("first read is synchronous");
        // Free space that hasn't moved isn't worth Finder's figure again.
        m.disk_quick = disk::quick_free_root().map(|f| (f, t0));
        m.tick(t0 + DISK_REFRESH);
        assert!(m.disk_reading.is_none(), "nothing moved, nothing read");
        // Space that moved is, and so is any reading once it's old.
        m.disk_quick = Some((u64::MAX / 2, t0));
        m.tick(t0 + DISK_REFRESH * 2);
        assert!(m.disk_reading.is_some(), "re-read started");
        assert_eq!(m.disk(), Some(first), "kept until it lands");
        let mut t = t0 + DISK_REFRESH * 2;
        for _ in 0..200 {
            if m.disk_reading.is_none() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
            t += Duration::from_millis(10);
            m.tick(t);
        }
        assert!(m.disk_reading.is_none(), "re-read landed");
        assert!(m.disk().is_some());
        m.tick(t0 + DISK_REREAD + DISK_REFRESH * 3);
        assert!(m.disk_reading.is_some(), "an old reading is read again");
    }
}
