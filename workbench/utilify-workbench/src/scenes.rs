//! Named states for headless snapshots (`--snap out.png --scene NAME`) and
//! for looking at the layout without clicking through to it.

use crate::app::App;
use crate::inspector::Mode;
use crate::palette;
use crate::tools::pipeline::Sel;
use utilify_chef::Recipe;

const TEXT: &str = "The quick brown fox jumps over the lazy dog.\n\
Pack my box with five dozen liquor jugs.\n\
How vexingly quick daft zebras jump!\n\
Sphinx of black quartz, judge my vow.";

const RECIPE: &str = r#"[
  {"op":"To Base64","args":["A-Za-z0-9+/="]},
  {"op":"To Hex","args":["Space",0]},
  {"op":"To Base32","args":["A-Z2-7="]}
]"#;

fn load(s: &mut App, recipe: &str, input: &str) {
    s.pipeline.input.replace_text(input);
    s.pipeline.input_changed();
    match Recipe::parse(recipe) {
        Ok(r) => s.pipeline.load_recipe(r),
        Err(e) => s.warn(format!("Scene recipe: {e}")),
    }
}

fn recipe(s: &mut App) {
    load(s, RECIPE, TEXT);
}

fn palette_with(s: &mut App, query: &str) {
    recipe(s);
    s.palette.open = true;
    s.palette.query.replace_text(query);
    palette::refresh(s);
}

pub static SCENES: &[(&str, fn(&mut App))] = &[
    ("empty", |_| {}),
    ("recipe", recipe),
    ("step", |s| {
        recipe(s);
        s.pipeline.selected = Sel::Step(s.pipeline.steps[1].id);
    }),
    ("hex", |s| {
        recipe(s);
        s.pipeline.selected = Sel::Input;
        s.pipeline.viewer.mode = Mode::Hex;
    }),
    ("error", |s| {
        load(
            s,
            r#"[{"op":"URL Encode","args":[false]},{"op":"From Hex","args":["Auto"]},{"op":"To Base64","args":["A-Za-z0-9+/="]}]"#,
            "zz! this is not hex",
        );
    }),
    ("paused", |s| {
        recipe(s);
        let id = s.pipeline.steps[1].id;
        s.pipeline.toggle_breakpoint(id);
        let off = s.pipeline.steps[2].id;
        s.pipeline.toggle_disabled(off);
    }),
    ("manual", |s| {
        recipe(s);
        s.pipeline.set_auto_bake(false);
        s.pipeline.input.replace_text("Changed, not baked yet");
        s.pipeline.input_changed();
    }),
    ("file", |s| {
        recipe(s);
        let bytes: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 13) as u8)
            .collect();
        s.pipeline.set_input_bytes("firmware.bin".into(), bytes);
        s.pipeline.selected = Sel::Input;
        s.pipeline.viewer.mode = Mode::Hex;
    }),
    ("palette", |s| palette_with(s, "")),
    ("palette-query", |s| palette_with(s, "b64")),
    ("palette-none", |s| palette_with(s, "zzzzqqq")),
    ("notice", |s| {
        recipe(s);
        s.say("Recipe copied in chef format");
    }),
    ("problem", |s| {
        recipe(s);
        s.warn("Couldn't open notes.txt: No such file or directory (os error 2)");
    }),
    ("inspect", |s| {
        s.show_tool(1);
        s.inspect.set_text(TEXT);
    }),
    ("inspect-empty", |s| s.show_tool(1)),
    ("inspect-hex", |s| {
        s.show_tool(1);
        let bytes: Vec<u8> = (0..6000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 11) as u8)
            .collect();
        s.inspect.set(Some("firmware.bin".into()), bytes);
        s.inspect.viewer.mode = Mode::Hex;
    }),
];

#[cfg(test)]
mod tests {
    use super::*;
    use utilify_chef::session::Session;

    /// Every scene sets up without panicking and its names are unique.
    #[test]
    fn scenes_set_up() {
        let mut names: Vec<&str> = SCENES.iter().map(|s| s.0).collect();
        for (_, setup) in SCENES {
            let mut app = App::new(None, Session::default(), None);
            setup(&mut app);
        }
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), SCENES.len());
    }

    #[test]
    fn the_scene_recipe_bakes() {
        let mut app = App::new(None, Session::default(), None);
        recipe(&mut app);
        assert!(app.pipeline.halt().is_none());
        assert_eq!(app.pipeline.steps.len(), 3);
        assert!(app.notice.is_none());
    }
}
