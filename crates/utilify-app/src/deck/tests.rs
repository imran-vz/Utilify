use super::*;
use rune::{Env, Mods};

fn deck() -> rune::Runtime<Deck> {
    let mut rt = app(None).headless_runtime(SIZE, Env::new(true, 2.0));
    rt.update(|d, _| d.set_snapshot(Arc::new(scenes::busy_for_tests())));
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
fn number_keys_walk_the_grid_order() {
    assert_eq!(Panel::for_digit('0'), Some(Panel::Overview));
    assert_eq!(Panel::for_digit('1'), Some(Panel::Network));
    assert_eq!(Panel::for_digit('2'), Some(Panel::Fans));
    assert_eq!(Panel::for_digit('3'), Some(Panel::Storage));
    assert_eq!(Panel::for_digit('4'), Some(Panel::Awake));
    assert_eq!(Panel::for_digit('5'), Some(Panel::Settings));
    assert_eq!(Panel::for_digit('6'), None);
    assert_eq!(Panel::Settings.step(true), Panel::Overview);
    assert_eq!(Panel::Overview.step(false), Panel::Settings);
    for inst in Inst::ALL {
        assert_eq!(Panel::for_digit(inst.digit()), Some(inst.panel()));
    }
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
fn the_same_snapshot_draws_nothing_again() {
    let mut rt = deck();
    rt.frame(1.0 / 60.0);
    let drawn = rt.state.plates.drawn();
    assert!(drawn > 0);
    // The engine sending the very same readings redraws no picture.
    let same = rt.state.snap.clone();
    rt.update(move |d, _| d.set_snapshot(same));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.plates.drawn(), drawn);

    // A new rate redraws the network's pictures and leaves the rest.
    let mut next = (*rt.state.snap).clone();
    next.rates.down *= 2.0;
    rt.update(move |d, _| d.set_snapshot(Arc::new(next)));
    rt.frame(1.0 / 60.0);
    let after = rt.state.plates.drawn();
    assert!(after > drawn && after - drawn <= 3, "{drawn} -> {after}");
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
