//! The tools the workbench hosts. A tool is one entry in [`TOOLS`]: its
//! name and glyph for the rail, a view for the content area, and a few
//! hooks. Its state is a field of [`App`]. Adding a tool is a module, a
//! state field and an entry here.

pub mod inspect;
pub mod pipeline;

use crate::app::App;
use crate::tex::{Art, art};
use crate::widgets::Ui;
use rune::{El, Tx};
use std::path::PathBuf;

/// Something the palette can run.
pub struct Command {
    pub title: &'static str,
    /// What it does, shown when it's highlighted.
    pub detail: &'static str,
    /// Its shortcut, for display (`⌘O`), or "".
    pub keys: &'static str,
    pub run: fn(&mut App, &mut Tx),
}

pub struct Tool {
    /// Stable id: element keys and scene names use it.
    pub id: &'static str,
    pub name: &'static str,
    /// One line on what it's for, shown in the rail's tooltip.
    pub about: &'static str,
    /// 13×13 pixel glyph for the rail.
    pub glyph: Art,
    /// The content area.
    pub view: fn(&App, &Ui) -> El,
    /// Controls for the right of the title band.
    pub band: fn(&App, &Ui) -> Vec<El>,
    /// Commands offered in the palette while this tool is showing.
    pub commands: fn() -> &'static [Command],
    /// Files dropped on the window or opened with ⌘O.
    pub open: fn(&mut App, &[PathBuf], &mut Tx),
    /// Runs with the app's poll; true when something the view reads
    /// changed.
    pub poll: fn(&mut App, f64, &mut Tx) -> bool,
}

pub static TOOLS: &[Tool] = &[
    Tool {
        id: "pipeline",
        name: "Pipeline",
        about: "Chain operations over some input",
        glyph: art::PIPELINE,
        view: pipeline::view,
        band: pipeline::band,
        commands: pipeline::commands,
        open: pipeline::open_files,
        poll: pipeline::poll,
    },
    Tool {
        id: "inspect",
        name: "Inspect",
        about: "Look at bytes: text, hex, entropy, histogram",
        glyph: art::INSPECT,
        view: inspect::view,
        band: inspect::band,
        commands: inspect::commands,
        open: inspect::open_files,
        poll: inspect::poll,
    },
];

/// The file's name, for messages.
pub fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_have_distinct_ids_and_square_glyphs() {
        let mut seen = std::collections::HashSet::new();
        for tool in TOOLS {
            assert!(seen.insert(tool.id), "{} registered twice", tool.id);
            assert!(!tool.name.is_empty() && !tool.about.is_empty());
            assert_eq!(tool.glyph.len(), 13, "{}", tool.id);
            assert!(tool.glyph.iter().all(|r| r.len() == 13), "{}", tool.id);
        }
        assert_eq!(TOOLS[0].id, "pipeline", "the workbench opens on it");
    }

    #[test]
    fn control_glyphs_are_nine_square() {
        for g in [
            art::CLOSE,
            art::UP,
            art::DOWN,
            art::PLUS,
            art::POWER,
            art::DOT,
            art::RING,
            art::STAR,
            art::CHEVRON,
            art::CHECK,
            art::RETURN,
        ] {
            assert_eq!(g.len(), 9);
            assert!(g.iter().all(|r| r.len() == 9), "{g:?}");
        }
    }
}
