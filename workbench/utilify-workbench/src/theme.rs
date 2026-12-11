//! The workbench's look: a monochrome instrument. Ink on paper, one accent
//! for things that need attention, sharp corners, and three faces: Geist for
//! labels, Geist Mono for data, Lilex for names and numbers that head a
//! section.

use rune::tok::{Family, TextStyle};
use rune::{Color, color};

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/geist/Geist-Regular.ttf"),
    include_bytes!("../../../assets/fonts/geist/Geist-Medium.ttf"),
    include_bytes!("../../../assets/fonts/geist-mono/GeistMono-Regular.ttf"),
    include_bytes!("../../../assets/fonts/geist-mono/GeistMono-Medium.ttf"),
    include_bytes!("../../../assets/fonts/lilex/Lilex-SemiBold.ttf"),
];
/// (sans, mono) for [`Family::Sans`] and [`Family::Mono`].
pub const FAMILIES: (&str, &str) = ("Geist", "Geist Mono");
const DISPLAY: Family = Family::Named("Lilex");

/// Labels and prose.
pub const BODY: TextStyle = TextStyle::new(13.0, 400.0);
pub const LABEL: TextStyle = TextStyle::new(12.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(11.5, 400.0);
/// Data: fixed pitch, tabular.
pub const MONO: TextStyle = TextStyle::new(12.0, 400.0).mono().lh(18.0);
pub const MONO_SMALL: TextStyle = TextStyle::new(11.0, 400.0).mono().lh(16.0);
/// Tiny capitals over a value or a section (`BYTES`, `OUTPUT`).
pub const CAPS: TextStyle = TextStyle::new(9.5, 500.0).mono().tracking(0.9).lh(12.0);
/// Operation names.
pub const NAME: TextStyle = TextStyle::new(13.5, 600.0).family(DISPLAY).lh(18.0);
/// Stage numbers and the tool's title.
pub const DIGITS: TextStyle = TextStyle::new(13.0, 600.0).family(DISPLAY).lh(18.0);
pub const TITLE: TextStyle = TextStyle::new(15.0, 600.0)
    .family(DISPLAY)
    .tracking(0.6)
    .lh(20.0);
/// Advance of one character of [`MONO`], in points (Geist Mono is 0.6 em
/// wide). The data views wrap by it.
pub const MONO_ADVANCE: f32 = 7.2;
/// Line height of [`MONO`]: one row of a data view.
pub const ROW_H: f32 = 18.0;

/// Width of the tool rail and height of the title band.
pub const RAIL_W: f32 = 76.0;
pub const BAND_H: f32 = 48.0;

/// The colours of one appearance.
#[derive(Clone, Copy)]
pub struct Look {
    pub dark: bool,
    /// The desk the cards sit on: the darkest thing in the window.
    pub paper: Color,
    /// Cards, the rail, the title band and the inspector: clearly off the
    /// paper, so what you work on stands out from where it sits.
    pub panel: Color,
    /// Fields inside a card.
    pub well: Color,
    pub ink: Color,
    pub ink2: Color,
    pub ink3: Color,
    pub line: Color,
    /// Structural lines that should read: card edges, the spine.
    pub rule: Color,
    /// Errors, breakpoints, the bake light.
    pub accent: Color,
    pub hover: Color,
    pub press: Color,
    pub selection: Color,
}

fn hex(s: &str) -> Color {
    color::hex(s).unwrap_or(Color::BLACK)
}

pub fn look(dark: bool) -> Look {
    if dark {
        let ink = hex("#f1efe7");
        Look {
            dark,
            paper: hex("#050506"),
            panel: hex("#17171a"),
            well: hex("#242428"),
            ink,
            ink2: hex("#a09e96"),
            ink3: hex("#65645f"),
            line: hex("#2f2f34"),
            rule: hex("#4d4d54"),
            accent: hex("#ff6b1a"),
            hover: ink.alpha(0.07),
            press: ink.alpha(0.13),
            selection: hex("#ff6b1a").alpha(0.35),
        }
    } else {
        let ink = hex("#111110");
        Look {
            dark,
            paper: hex("#dddbd0"),
            panel: hex("#f6f5ef"),
            well: hex("#fdfcf8"),
            ink,
            ink2: hex("#55544e"),
            ink3: hex("#8b8a82"),
            line: hex("#cfcdc1"),
            rule: hex("#a3a196"),
            accent: hex("#d8430a"),
            hover: ink.alpha(0.06),
            press: ink.alpha(0.12),
            selection: hex("#d8430a").alpha(0.28),
        }
    }
}
