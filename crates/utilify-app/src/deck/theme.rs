//! The deck's palette and type: one ink on one ground, following the
//! system's appearance, a single accent for alarms and active state, and a
//! hue per instrument for what it measures.
//!
//! The hues mark data only: graphs, gauges, the block matrix, a switch
//! that is on, and the arrows that say which line is which. Numbers and
//! words stay in the ink. They were checked as a set against the faces
//! they sit on, in both appearances (lightness band, chroma, separation
//! under the three common colour-vision deficiencies, 3:1 contrast).

use rune::{Color, TextStyle};

/// The colours of one appearance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub dark: bool,
    /// The deck's background.
    pub ground: Color,
    /// A module's face, a touch off the ground.
    pub face: Color,
    /// Face of a control under the pointer.
    pub lift: Color,
    /// Text, numerals and every dither pattern.
    pub ink: Color,
    /// Secondary text.
    pub dim: Color,
    /// Captions, units, things switched off.
    pub faint: Color,
    /// Module and control outlines.
    pub line: Color,
    /// Rules inside a module.
    pub rule: Color,
    /// Alarms and whatever is active right now.
    pub accent: Color,
    /// Download and upload.
    pub down: Color,
    pub up: Color,
    /// Temperatures and fans.
    pub heat: Color,
    /// Storage below the warning line, and past it (past the critical
    /// line it takes the accent). In light mode the two are hard to tell
    /// apart for red-green colour blindness; they never show side by side,
    /// and the chip's words and the matrix's fill say the same thing.
    pub good: Color,
    pub warn: Color,
    /// A keep-awake session.
    pub awake: Color,
}

fn hex(s: &str) -> Color {
    rune::color::hex(s).unwrap_or(Color::BLACK)
}

impl Ink {
    pub fn of(dark: bool) -> Ink {
        if dark {
            let ink = hex("#ECE8DF");
            Ink {
                dark,
                ground: hex("#09090A"),
                face: hex("#0F0F11"),
                lift: hex("#1B1B1E"),
                ink,
                dim: ink.alpha(0.62),
                faint: ink.alpha(0.38),
                line: ink.alpha(0.20),
                rule: ink.alpha(0.10),
                accent: hex("#FF5A1F"),
                down: hex("#338CED"),
                up: hex("#00A888"),
                heat: hex("#D28E05"),
                good: hex("#0AAC23"),
                warn: hex("#FBB315"),
                awake: hex("#9887EF"),
            }
        } else {
            let ink = hex("#141413");
            Ink {
                dark,
                ground: hex("#EFECE4"),
                face: hex("#F6F4EE"),
                lift: hex("#E3DFD4"),
                ink,
                dim: ink.alpha(0.66),
                faint: ink.alpha(0.44),
                line: ink.alpha(0.26),
                rule: ink.alpha(0.12),
                accent: hex("#D9400B"),
                down: hex("#257DE0"),
                up: hex("#00967A"),
                heat: hex("#B57D00"),
                good: hex("#008A17"),
                warn: hex("#A86F00"),
                awake: hex("#6A4CE2"),
            }
        }
    }
}

/// Type. Geist for words, Geist Mono for anything that counts.
pub mod ty {
    use super::TextStyle;

    /// Row titles, button text.
    pub const BODY: TextStyle = TextStyle::new(12.5, 400.0).lh(16.0);
    pub const STRONG: TextStyle = TextStyle::new(12.5, 500.0).lh(16.0);
    /// Details under a title, captions.
    pub const SMALL: TextStyle = TextStyle::new(11.0, 400.0).lh(14.0);
    /// Section headings: small capitals, spaced out.
    pub const HEAD: TextStyle = TextStyle::new(9.5, 500.0).mono().lh(12.0).tracking(1.1);
    /// Numbers in rows and captions.
    pub const NUM: TextStyle = TextStyle::new(11.5, 400.0).mono().lh(14.0);
    pub const NUM_STRONG: TextStyle = TextStyle::new(11.5, 500.0).mono().lh(14.0);
    pub const NUM_SMALL: TextStyle = TextStyle::new(10.0, 400.0).mono().lh(12.0);
    /// Button and segment labels.
    pub const KEY: TextStyle = TextStyle::new(10.5, 500.0).mono().lh(12.0).tracking(0.4);
}
