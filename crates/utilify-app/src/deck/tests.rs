use super::*;
use rune::{Env, Mods};

fn deck() -> rune::Runtime<Deck> {
    let mut rt = app(None).headless_runtime(SIZE, Env::new(true, 2.0));
    rt.update(|d, _| {
        d.set_snapshot(Arc::new(scenes::busy_for_tests()));
    });
    rt.frame(0.0);
    rt
}

fn press(rt: &mut rune::Runtime<Deck>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

fn click(rt: &mut rune::Runtime<Deck>, key: &str) {
    assert!(rt.find(key).is_some(), "no element keyed {key}");
    rt.click(key);
    rt.frame(1.0 / 60.0);
}

#[test]
fn panels_parse_by_name() {
    for p in Panel::ALL {
        assert_eq!(Panel::parse(p.name()), Some(p));
    }
    assert_eq!(Panel::parse(" Fans "), Some(Panel::Fans));
    assert_eq!(Panel::parse("nope"), None);
}

#[test]
fn every_instrument_has_a_place_in_every_layout() {
    for panel in Panel::ALL {
        let mut full = 0;
        for inst in Inst::ALL {
            let ([x, y, w, h], size) = inst.place(panel);
            assert!(x >= 0.0 && y >= 0.0 && x + w <= SIZE.0 && y + h <= SIZE.1);
            full += (size == Size::Full) as usize;
        }
        let zoomed = Inst::ALL.iter().any(|i| i.panel() == panel);
        assert_eq!(full, zoomed as usize, "{panel:?}");
    }
}

#[test]
fn every_panel_has_its_key() {
    assert_eq!(Panel::for_key('0'), Some(Panel::Overview));
    assert_eq!(Panel::for_key('1'), Some(Panel::Network));
    assert_eq!(Panel::for_key('2'), Some(Panel::Fans));
    assert_eq!(Panel::for_key('3'), Some(Panel::Storage));
    assert_eq!(Panel::for_key('4'), Some(Panel::Awake));
    assert_eq!(Panel::for_key('5'), Some(Panel::Settings));
    assert_eq!(Panel::for_key('6'), None);
    assert_eq!(Panel::for_key('d'), Some(Panel::Downloads));
    assert_eq!(Panel::for_key('D'), Some(Panel::Downloads));
    assert_eq!(Panel::Settings.step(true), Panel::Overview);
    assert_eq!(Panel::Overview.step(false), Panel::Settings);
    for inst in Inst::ALL {
        assert_eq!(Panel::for_key(inst.cap()), Some(inst.panel()));
    }
    // Next and previous come by every panel once.
    let mut at = Panel::Overview;
    let mut seen = std::collections::HashSet::new();
    while seen.insert(at) {
        at = at.step(true);
    }
    assert_eq!(seen.len(), Panel::ALL.len());
}

#[test]
fn pressing_an_instrument_zooms_it_and_escape_steps_back() {
    let mut rt = deck();
    assert_eq!(rt.state.panel, Panel::Overview);
    assert!(rt.find("system-line").is_some());

    click(&mut rt, "network");
    assert_eq!(rt.state.panel, Panel::Network);
    assert!(rt.find("rail/home").is_some());
    assert!(rt.find("speed-test").is_some(), "the zoomed controls");

    // The rail hops straight to another instrument.
    click(&mut rt, "storage");
    assert_eq!(rt.state.panel, Panel::Storage);

    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.panel, Panel::Overview);

    click(&mut rt, "awake");
    click(&mut rt, "rail/home");
    assert_eq!(rt.state.panel, Panel::Overview);

    click(&mut rt, "thermal");
    click(&mut rt, "close-panel");
    assert_eq!(rt.state.panel, Panel::Overview);
}

#[test]
fn number_keys_jump_and_the_system_panel_opens() {
    let mut rt = deck();
    press(&mut rt, Key::Text("3".into()));
    assert_eq!(rt.state.panel, Panel::Storage);
    press(&mut rt, Key::Text("2".into()));
    assert_eq!(rt.state.panel, Panel::Fans);
    press(&mut rt, Key::Command(','));
    assert_eq!(rt.state.panel, Panel::Settings);
    assert!(rt.find("health-check").is_some());
    press(&mut rt, Key::Text("0".into()));
    assert_eq!(rt.state.panel, Panel::Overview);
    click(&mut rt, "open-system");
    assert_eq!(rt.state.panel, Panel::Settings);
}

#[test]
fn rects_do_not_overlap() {
    for panel in Panel::ALL {
        let rects: Vec<[f32; 4]> = Inst::ALL.iter().map(|i| i.place(panel).0).collect();
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let apart = a[0] + a[2] <= b[0]
                    || b[0] + b[2] <= a[0]
                    || a[1] + a[3] <= b[1]
                    || b[1] + b[3] <= a[1];
                assert!(apart, "{panel:?}: {a:?} {b:?}");
            }
        }
    }
}

#[test]
fn links_go_in_by_shortcut_and_paste() {
    let mut rt = deck();
    press(&mut rt, Key::Text("d".into()));
    assert_eq!(rt.state.panel, Panel::Downloads);
    assert!(!rt.state.ui.link.focused, "D is for looking");
    press(&mut rt, Key::Text("1".into()));
    assert_eq!(rt.state.panel, Panel::Network);

    // ⌘D goes to the field, and digits typed there stay there.
    press(&mut rt, Key::Command('d'));
    assert_eq!(rt.state.panel, Panel::Downloads);
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Text("1".into()));
    assert_eq!(rt.state.panel, Panel::Downloads);
    assert_eq!(rt.state.ui.link.text, "1");
    press(&mut rt, Key::Enter);
    assert_eq!(
        rt.state.ui.link_hint.as_deref(),
        Some("That doesn't look like a link")
    );
    assert_eq!(rt.state.ui.link.text, "1", "kept, to be fixed");
    press(&mut rt, Key::Escape);
    press(&mut rt, Key::Escape);
    assert_eq!(rt.state.panel, Panel::Overview);

    // ⌘V from anywhere fills the field in; Return starts it.
    rt.paste("have a look: https://example.com/a.zip");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.panel, Panel::Downloads);
    assert_eq!(rt.state.ui.link.text, "https://example.com/a.zip");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.ui.link.text, "");
    assert_eq!(rt.state.ui.link_hint, None);

    click(&mut rt, "rail/home");
    rt.paste("no link in here");
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.panel, Panel::Overview);
    assert!(rt.state.ui.toast.is_some());
}

#[test]
fn progress_lands_without_the_view_running() {
    let mut rt = deck();
    press(&mut rt, Key::Text("d".into()));
    // Until the zoom has landed and its view has settled.
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let same = rt.state.snap.clone();
    rt.update_if(move |d, _| d.set_snapshot(same));
    let mut next = (*rt.state.snap).clone();
    let mut list = (*next.downloads).clone();
    list.list[0].done += 90_000_000;
    list.list[0].pieces[0].1 += 90_000_000;
    let caption = format!("{} of", utilify_core::format::bytes(list.list[0].done));
    next.downloads = Arc::new(list);
    let viewed = rt.update_if(move |d, _| d.set_snapshot(Arc::new(next)));
    assert!(!viewed, "the view had nothing new to build");
    assert!(rt.state.texts.get("dl/1/caption").starts_with(&caption));
}

#[test]
fn the_same_snapshot_draws_nothing_again() {
    let mut rt = deck();
    rt.frame(1.0 / 60.0);
    let drawn = rt.state.plates.drawn();
    assert!(drawn > 0);
    // The engine sending the very same readings redraws no picture.
    let same = rt.state.snap.clone();
    rt.update_if(move |d, _| d.set_snapshot(same));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.plates.drawn(), drawn);

    // A new rate redraws the network's pictures and leaves the rest.
    let mut next = (*rt.state.snap).clone();
    next.rates.down *= 2.0;
    rt.update_if(move |d, _| d.set_snapshot(Arc::new(next)));
    rt.frame(1.0 / 60.0);
    let after = rt.state.plates.drawn();
    assert!(after > drawn && after - drawn <= 3, "{drawn} -> {after}");
}

#[test]
fn a_reading_lands_without_the_view_running() {
    let mut rt = deck();
    rt.frame(1.0 / 60.0);
    let drawn = rt.state.plates.drawn();
    // Speeds and temperatures move, but no number gains a digit.
    let mut next = (*rt.state.snap).clone();
    for f in &mut next.fans.fans {
        f.info.current += 3.0;
    }
    for x in &mut next.fans.sensors {
        x.celsius += 0.3;
    }
    let rpm = format!("{:.0} rpm", next.fans.fans[0].info.current);
    let viewed = rt.update_if(move |d, _| d.set_snapshot(Arc::new(next)));
    assert!(!viewed, "the view had nothing new to build");
    rt.frame(1.0 / 60.0);
    // What moved went straight to the bound text and pictures.
    assert_eq!(rt.state.texts.get("thermal/tile/rpm0"), rpm);
    assert!(rt.state.plates.drawn() > drawn);
    // A number growing a digit changes the layout, so that runs the view.
    let mut wider = (*rt.state.snap).clone();
    wider.rates.down = 123_456_789.0;
    assert!(rt.update_if(move |d, _| d.set_snapshot(Arc::new(wider))));
}

#[test]
fn every_scene_builds_in_both_themes() {
    for (name, scene) in scenes::SCENES {
        for dark in [true, false] {
            let mut rt = app(None).headless_runtime(SIZE, Env::new(dark, 1.0));
            rt.update(|d, _| scene(d));
            rt.frame(0.0);
            assert!(rt.find("deck").is_some(), "{name}");
        }
    }
}

#[test]
fn a_toast_comes_down_by_itself() {
    let mut rt = deck();
    rt.update(|d, tx| d.toast(tx, "Results copied", None));
    rt.frame(1.0 / 60.0);
    assert!(rt.find("toast").is_some());
    rt.frame(TOAST_FOR.as_secs_f64() + 0.5);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.ui.toast.is_none());
}

#[test]
fn the_zoom_moves_the_instrument_and_then_rests() {
    let mut rt = deck();
    rt.frame(1.0 / 60.0);
    assert!(!rt.animating(), "the grid at rest draws no frames");
    assert_eq!(rt.next_wake(), None, "and asks for no wake");
    let home = rt.find("thermal").unwrap();
    rt.click("thermal");
    rt.frame(1.0 / 60.0);
    rt.frame(0.08);
    let mid = rt.find("thermal").unwrap();
    for _ in 0..120 {
        rt.frame(1.0 / 60.0);
    }
    let end = rt.find("thermal").unwrap();
    assert!(mid.0 < home.0 && mid.0 > end.0, "{home:?} {mid:?} {end:?}");
    // Once it has landed nothing is left moving.
    assert!(!rt.animating());
    assert_eq!(rt.next_wake(), None);
}

/// What the deck costs on the UI thread, fed the way the engine feeds it,
/// on a snapshot shaped like a real one: a full rate history and 30 days
/// of storage samples (2,880, where the scenes have 84). Run with
///
///   cargo test --release -p utilify-app deck::tests::bench -- --ignored --nocapture
///
/// While the deck is open the engine sends two snapshots a second: its
/// tick (a new rate sample, the totals, the clock) and the fan thread's
/// reading (fan speeds and every sensor). Each is timed from the update
/// to the end of the frame that shows it, on each panel. Then:
///
/// - zoom: the frame a press lands on, and every frame of the zoom while
///   both kinds of snapshot keep arriving (the worst one is the hitch);
/// - still: a frame with nothing new.
#[test]
#[ignore]
fn bench() {
    use std::time::{Duration, Instant};
    use utilify_core::disk::DiskUsage;
    use utilify_core::disk_history::{self, DiskHistory};
    use utilify_core::history::RatePoint;

    fn realistic() -> Snapshot {
        let mut s = scenes::busy_for_tests();
        let now = disk_history::unix_now();
        let step = disk_history::SAMPLE_EVERY.as_secs();
        let n = disk_history::RETAIN.as_secs() / step;
        let mut h = DiskHistory::default();
        for i in 0..n {
            let used = 300_000_000_000 + i * 7_000_000 + (i * 7919 % 13) * 50_000_000;
            h.record(
                now - (n - i) * step,
                DiskUsage {
                    total: 494_000_000_000,
                    available: 494_000_000_000 - used,
                },
            );
        }
        s.disk_history = Arc::new(h);
        s
    }

    /// A repeatable stand-in for noise, in 0..1.
    fn wobble(i: u64, k: u64) -> f64 {
        (i.wrapping_mul(2_654_435_761).wrapping_add(k * 40_503) % 1000) as f64 / 1000.0
    }

    /// The engine's tick: one more rate sample, a second later.
    fn net_tick(prev: &Snapshot, i: u64) -> Snapshot {
        let mut s = prev.clone();
        s.at += Duration::from_secs(1);
        let p = RatePoint {
            down: 2e6 * (1.0 + 3.0 * wobble(i, 1)),
            up: 3e5 * (1.0 + wobble(i, 2)),
        };
        if s.history.len() >= utilify_core::monitor::HISTORY_LEN {
            s.history.remove(0);
        }
        s.history.push(p);
        s.rates.down = p.down;
        s.rates.up = p.up;
        s.totals.0 += p.down as u64;
        s.totals.1 += p.up as u64;
        s
    }

    /// The fan thread's reading: speeds and sensors that moved a little.
    fn fan_reading(prev: &Snapshot, i: u64) -> Snapshot {
        let mut s = prev.clone();
        for (n, f) in s.fans.fans.iter_mut().enumerate() {
            f.info.current = 1800.0 + 40.0 * wobble(i, 3 + n as u64) as f32;
        }
        for (n, x) in s.fans.sensors.iter_mut().enumerate() {
            x.celsius = 50.0 + 10.0 * wobble(i, 10 + n as u64) as f32;
        }
        s.fans.read_at = Some(s.at);
        s
    }

    fn us(t: Instant) -> f64 {
        t.elapsed().as_secs_f64() * 1e6
    }

    fn stats(name: &str, mut us: Vec<f64>) -> f64 {
        us.sort_by(f64::total_cmp);
        let at = |q: f64| us[((us.len() - 1) as f64 * q).round() as usize];
        let mean = us.iter().sum::<f64>() / us.len() as f64;
        println!(
            "{name:<30} p50 {:>8.1} us  p99 {:>8.1} us  max {:>8.1} us  mean {:>8.1} us",
            at(0.5),
            at(0.99),
            at(1.0),
            mean
        );
        mean
    }

    /// Snapshots that needed the view to run, since the last look.
    static VIEWS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn views() -> usize {
        VIEWS.swap(0, std::sync::atomic::Ordering::Relaxed)
    }

    /// Hand the deck `snap` and draw the frame that shows it. Returns the
    /// time in the deck's update (the deck's own work, and the view and
    /// layout when it asked for them) and the whole, update and frame.
    fn deliver(rt: &mut rune::Runtime<Deck>, snap: &Snapshot) -> (f64, f64) {
        let snap = Arc::new(snap.clone());
        let t = Instant::now();
        rt.update_if(move |d, _| {
            let ran = d.set_snapshot(snap);
            VIEWS.fetch_add(ran as usize, std::sync::atomic::Ordering::Relaxed);
            ran
        });
        let update = us(t);
        rt.frame(1.0 / 60.0);
        (update, us(t))
    }

    let mut snap = realistic();
    println!(
        "snapshot: {} rate samples, {} storage samples",
        snap.history.len(),
        snap.disk_history.samples().len()
    );
    let mut rt = app(None).headless_runtime(SIZE, Env::new(true, 2.0));
    deliver(&mut rt, &snap);
    let mut i = 0u64;

    // UTILIFY_BENCH_SPIN=<secs>: feed the grid that long, for a sampler.
    if let Some(secs) = std::env::var("UTILIFY_BENCH_SPIN")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    {
        if let Some(p) = std::env::var("UTILIFY_BENCH_PANEL")
            .ok()
            .and_then(|s| s.chars().next())
            .and_then(Panel::for_key)
        {
            rt.update(move |d, _| d.show(p));
            for _ in 0..60 {
                rt.frame(1.0 / 60.0);
            }
        }
        let until = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < until {
            i += 1;
            snap = net_tick(&snap, i);
            deliver(&mut rt, &snap);
            snap = fan_reading(&snap, i);
            deliver(&mut rt, &snap);
        }
        return;
    }

    let panels = [
        Panel::Overview,
        Panel::Network,
        Panel::Fans,
        Panel::Storage,
        Panel::Awake,
        Panel::Settings,
    ];
    let (mut second, mut update_second) = (0.0, 0.0);
    for panel in panels {
        rt.update(move |d, _| d.show(panel));
        // Let the zoom land.
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let (mut net, mut fan) = (Vec::new(), Vec::new());
        let (mut net_update, mut fan_update) = (Vec::new(), Vec::new());
        let (mut net_views, mut fan_views) = (0, 0);
        views();
        for _ in 0..300 {
            i += 1;
            snap = net_tick(&snap, i);
            let (update, all) = deliver(&mut rt, &snap);
            net.push(all);
            net_update.push(update);
            net_views += views();
            snap = fan_reading(&snap, i);
            let (update, all) = deliver(&mut rt, &snap);
            fan.push(all);
            fan_update.push(update);
            fan_views += views();
        }
        second += stats(&format!("tick {}", panel.name()), net);
        update_second += stats("  of which update", net_update);
        println!("{:<30} view ran {net_views} of 300", "");
        second += stats(&format!("fans {}", panel.name()), fan);
        update_second += stats("  of which update", fan_update);
        println!("{:<30} view ran {fan_views} of 300", "");
    }
    println!(
        "{:<30} {:>11.1} us",
        "one open second, all panels",
        second / panels.len() as f64
    );
    println!(
        "{:<30} {:>11.1} us",
        "  of which update",
        update_second / panels.len() as f64
    );

    let (mut press, mut moving) = (Vec::new(), Vec::new());
    for _ in 0..20 {
        for panel in [Panel::Network, Panel::Storage, Panel::Fans, Panel::Overview] {
            let t = Instant::now();
            rt.update(move |d, _| d.show(panel));
            rt.frame(1.0 / 60.0);
            press.push(us(t));
            // The zoom takes about 0.3 s, and readings land in the middle
            // of it.
            for f in 0..30 {
                if f == 4 || f == 11 {
                    i += 1;
                    snap = if f == 4 {
                        net_tick(&snap, i)
                    } else {
                        fan_reading(&snap, i)
                    };
                    moving.push(deliver(&mut rt, &snap).1);
                    continue;
                }
                let t = Instant::now();
                rt.frame(1.0 / 60.0);
                moving.push(us(t));
            }
        }
    }
    stats("zoom: press frame", press);
    stats("zoom: frames, readings landing", moving);

    let mut still = Vec::new();
    for _ in 0..500 {
        let t = Instant::now();
        rt.frame(1.0 / 60.0);
        still.push(us(t));
    }
    stats("still frame", still);
}
