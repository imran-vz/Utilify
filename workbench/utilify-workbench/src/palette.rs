//! The command palette (⌘K): the one place operations are found and added,
//! and where every command lives. Typing filters by name, category and
//! description; Return adds the highlighted operation after the selected
//! step, or at the point the palette was opened from.

use crate::app::App;
use crate::fuzzy;
use crate::tex::art;
use crate::theme;
use crate::tools::Command;
use crate::widgets::{self, Ui, caps, caps_in};
use rune::{Color, El, Key, KeyEvent, ScrollSpec, Span, TextEdit, Tx, col, el, row, spacer, text};
use utilify_chef::Operation;

/// Rows shown at most; the list is for picking, not browsing everything.
const MAX_HITS: usize = 60;
const WIDTH: f32 = 640.0;
const ROW_H: f32 = 32.0;

#[derive(Clone, Copy)]
pub enum Entry {
    Op(&'static Operation),
    Command(&'static Command),
    /// A CyberChef operation that isn't ported yet.
    Missing(&'static str),
}

impl Entry {
    pub fn title(&self) -> &'static str {
        match self {
            Entry::Op(op) => op.name,
            Entry::Command(c) => c.title,
            Entry::Missing(name) => name,
        }
    }
}

pub struct Hit {
    pub entry: Entry,
    /// Characters of the title the query matched, to highlight.
    pub at: Vec<usize>,
}

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    pub query: TextEdit,
    /// Index into `hits` of the highlighted row.
    pub picked: usize,
    /// Step index a picked operation is inserted at; `None` is after the
    /// selected step.
    pub at: Option<usize>,
    pub hits: Vec<Hit>,
}

impl Palette {
    pub fn close(&mut self) {
        self.open = false;
        self.query.focused = false;
        self.hits.clear();
    }
}

/// Rank everything against `query`. Operations match on their name first,
/// then category, then description; favourites lead when nothing is typed.
pub fn search(query: &str, favourites: &[String], commands: &[&'static Command]) -> Vec<Hit> {
    let query = query.trim();
    let mut scored: Vec<(i32, usize, Hit)> = Vec::new();
    let mut order = 0;
    let mut add = |score: i32, entry: Entry, at: Vec<usize>, scored: &mut Vec<_>| {
        scored.push((score, order, Hit { entry, at }));
        order += 1;
    };
    if query.is_empty() {
        for name in favourites {
            if let Some(op) = utilify_chef::find(name) {
                add(2, Entry::Op(op), vec![], &mut scored);
            }
        }
        for c in commands {
            add(1, Entry::Command(c), vec![], &mut scored);
        }
        for op in utilify_chef::operations() {
            if !favourites.iter().any(|f| f == op.name) {
                add(0, Entry::Op(op), vec![], &mut scored);
            }
        }
    } else {
        for op in utilify_chef::operations() {
            if let Some(m) = fuzzy::matches(query, op.name) {
                let fav = favourites.iter().any(|f| f == op.name) as i32;
                add(1000 + m.score + 6 * fav, Entry::Op(op), m.at, &mut scored);
            } else if fuzzy::contains_words(query, op.category) {
                add(200, Entry::Op(op), vec![], &mut scored);
            } else if fuzzy::contains_words(query, op.description) {
                add(100, Entry::Op(op), vec![], &mut scored);
            }
        }
        for c in commands {
            if let Some(m) = fuzzy::matches(query, c.title) {
                add(1000 + m.score, Entry::Command(c), m.at, &mut scored);
            }
        }
        // Catalog names not ported yet, so a search for one says why it
        // isn't there.
        let mut missing = 0;
        for (_, names) in utilify_chef::catalog::CATEGORIES {
            for &name in *names {
                if missing < 4
                    && utilify_chef::find(name).is_none()
                    && let Some(m) = fuzzy::matches(query, name)
                    && m.score > 20
                {
                    add(m.score - 500, Entry::Missing(name), m.at, &mut scored);
                    missing += 1;
                }
            }
        }
    }
    // Equal scores: the shorter name is the closer match ("To Hex" before
    // "To Hexdump"), then catalog order.
    let len = |h: &Hit| {
        if query.is_empty() {
            0
        } else {
            h.entry.title().len()
        }
    };
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(len(&a.2).cmp(&len(&b.2)))
            .then(a.1.cmp(&b.1))
    });
    scored.truncate(MAX_HITS);
    scored.into_iter().map(|(_, _, hit)| hit).collect()
}

fn commands_for(s: &App) -> Vec<&'static Command> {
    (s.tool().commands)()
        .iter()
        .chain(crate::shell::COMMANDS)
        .collect()
}

pub fn refresh(s: &mut App) {
    let commands = commands_for(s);
    s.palette.hits = search(&s.palette.query.text, &s.pipeline.favourites, &commands);
    s.palette.picked = 0;
}

/// Open the palette to add a step at `at` (`None`: after the selection).
pub fn open_at(s: &mut App, at: Option<usize>, tx: &mut Tx) {
    s.palette.open = true;
    s.palette.at = at;
    s.palette.query = TextEdit::new("");
    s.palette.query.focused = true;
    refresh(s);
    tx.focus_when_shown("palette-query", false);
    tx.instant();
}

pub fn toggle(s: &mut App, tx: &mut Tx) {
    if s.palette.open {
        dismiss(s, tx);
    } else {
        open_at(s, None, tx);
    }
}

fn dismiss(s: &mut App, tx: &mut Tx) {
    s.palette.close();
    tx.instant();
}

/// Run the highlighted row.
fn accept(s: &mut App, tx: &mut Tx) {
    let Some(hit) = s.palette.hits.get(s.palette.picked) else {
        return;
    };
    match hit.entry {
        Entry::Op(op) => {
            // Adding an operation is a Pipeline act, whatever tool shows.
            let at = s.palette.at.unwrap_or_else(|| s.pipeline.insert_point());
            let id = s.pipeline.add_op(op, Some(at));
            s.tool = 0;
            s.palette.close();
            tx.instant();
            tx.scroll_into_view(format!("step-{id}"));
        }
        Entry::Command(c) => {
            s.palette.close();
            tx.instant();
            (c.run)(s, tx);
        }
        Entry::Missing(_) => {}
    }
}

fn move_pick(s: &mut App, by: isize, tx: &mut Tx) {
    let n = s.palette.hits.len();
    if n == 0 {
        return;
    }
    s.palette.picked = (s.palette.picked as isize + by).rem_euclid(n as isize) as usize;
    tx.scroll_into_view(format!("hit-{}", s.palette.picked));
    tx.instant();
}

/// The palette as an overlay over the whole window, or nothing when shut.
pub fn view(s: &App, ui: &Ui) -> Option<El> {
    let p = &s.palette;
    if !p.open {
        return None;
    }
    let l = &ui.look;
    let (win_w, win_h) = ui.win;
    let width = WIDTH.min(win_w - 48.0);
    let top = (win_h * 0.14).clamp(56.0, 140.0);
    let list_h = (win_h - top - 220.0).clamp(ROW_H * 4.0, ROW_H * 11.0);

    let query = rune::text_input(&p.query, theme::BODY.lh(28.0))
        .key("palette-query")
        .label("Search operations and commands")
        .single_line()
        .grow(1.0)
        .h(28.0)
        .color(l.ink)
        .caret(l.accent, l.selection)
        .no_focus_ring()
        .placeholder("Search operations and commands", l.ink3)
        .on_edit(|s: &mut App| &mut s.palette.query)
        .on_input_change(|s: &mut App, tx: &mut Tx| {
            refresh(s);
            tx.instant();
        })
        .on_input_key(|s: &mut App, ev: &KeyEvent, tx: &mut Tx| {
            match ev.key {
                Key::Down => move_pick(s, 1, tx),
                Key::Up => move_pick(s, -1, tx),
                Key::PageDown => move_pick(s, 8, tx),
                Key::PageUp => move_pick(s, -8, tx),
                Key::Escape => dismiss(s, tx),
                Key::Enter => accept(s, tx),
                Key::Command('d') => {
                    if let Some(Hit {
                        entry: Entry::Op(op),
                        ..
                    }) = s.palette.hits.get(s.palette.picked)
                    {
                        s.pipeline.toggle_favourite(op.name);
                    }
                }
                _ => return false,
            }
            true
        })
        .on_submit(accept);

    let where_to = match p.at {
        Some(0) => "adds as step 01".to_string(),
        Some(i) => format!("adds as step {:02}", i + 1),
        None => format!("adds as step {:02}", s.pipeline.insert_point() + 1),
    };
    let head = row()
        .h(52.0)
        .px(16.0)
        .gap(12.0)
        .items_center()
        .child(ui.tex.glyph(art::PLUS, 2.0, l.ink).a11y_hidden())
        .child(query)
        .child(caps(ui, where_to));

    let mut list = col().key("hits").w_full();
    for (i, hit) in p.hits.iter().enumerate() {
        list = list.child(hit_row(s, ui, i, hit));
    }
    if p.hits.is_empty() {
        list = list.child(
            col()
                .padding(18.0)
                .gap(4.0)
                .child(
                    text(format!("Nothing matches \"{}\"", p.query.text.trim()))
                        .font(theme::NAME)
                        .color(l.ink),
                )
                .child(
                    text("Try a shorter word, or part of a name like base64 or hex.")
                        .font(theme::SMALL)
                        .color(l.ink2),
                ),
        );
    }

    let panel = col()
        .key("palette")
        .role("dialog")
        .label("Command palette")
        .w(width)
        .fill(l.panel)
        .border(1.0, l.ink)
        .shadow(
            18.0,
            48.0,
            Color::BLACK.alpha(if l.dark { 0.6 } else { 0.25 }),
        )
        .child(head)
        .child(el().h(1.0).w_full().fill(l.rule))
        .child(
            col()
                .key("palette-scroll")
                .w_full()
                .max_h(list_h)
                .scroll(ScrollSpec::default())
                .scroll_margin(ROW_H)
                .child(list),
        )
        .child(el().h(1.0).w_full().fill(l.rule))
        .child(detail(s, ui));

    Some(
        el().key("palette-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(if l.dark { 0.5 } else { 0.22 }))
            .transition(rune::Transition::none())
            .on_press(|s: &mut App, tx: &mut Tx| dismiss(s, tx))
            .child(
                col()
                    .absolute(((win_w - width) / 2.0).round(), top.round())
                    // A press inside the panel isn't a press on the scrim.
                    .on_press(|_: &mut App, _: &mut Tx| {})
                    .child(panel),
            ),
    )
}

fn hit_row(s: &App, ui: &Ui, i: usize, hit: &Hit) -> El {
    let l = &ui.look;
    let picked = i == s.palette.picked;
    let missing = matches!(hit.entry, Entry::Missing(_));
    let (ink, faint) = match (picked, missing) {
        (true, _) => (l.paper, l.paper.alpha(0.7)),
        (false, true) => (l.ink3, l.ink3),
        (false, false) => (l.ink, l.ink3),
    };
    let title = hit.entry.title();
    // Matched characters: underlined in the accent.
    let mark = if picked { l.paper } else { l.accent };
    let mut spans = Vec::new();
    for (ci, (byte, c)) in title.char_indices().enumerate() {
        if hit.at.contains(&ci) {
            spans.push(Span::new(byte, byte + c.len_utf8()).underline(mark));
        }
    }
    let name = rune::rich(title, spans)
        .font(theme::NAME)
        .color(ink)
        .nowrap()
        .truncate();
    let (tag, lead) = match hit.entry {
        Entry::Op(op) => (
            op.category,
            if s.pipeline.is_favourite(op.name) {
                ui.tex.glyph(art::STAR, 1.0, ink)
            } else {
                el().size(9.0, 9.0)
            },
        ),
        Entry::Command(c) => (
            if c.keys.is_empty() { "command" } else { c.keys },
            ui.tex.glyph(art::RETURN, 1.0, faint),
        ),
        Entry::Missing(_) => ("not available yet", el().size(9.0, 9.0)),
    };
    let mut r = row()
        .key(format!("hit-{i}"))
        .role("option")
        .label(title)
        .h(ROW_H)
        .px(16.0)
        .gap(12.0)
        .items_center()
        .fill(if picked { l.ink } else { Color::TRANSPARENT })
        .child(lead.a11y_hidden())
        .child(name)
        .child(spacer())
        .child(caps_in(tag, faint));
    if !missing {
        r = r
            .cursor(rune::Cursor::Pointer)
            .hover(if picked { Color::TRANSPARENT } else { l.hover })
            .on_press(move |s: &mut App, tx: &mut Tx| {
                s.palette.picked = i;
                accept(s, tx);
            });
    }
    r
}

/// What the highlighted row does, and the keys that work here.
fn detail(s: &App, ui: &Ui) -> El {
    let l = &ui.look;
    let about = match s.palette.hits.get(s.palette.picked).map(|h| h.entry) {
        Some(Entry::Op(op)) => op.description,
        Some(Entry::Command(c)) => c.detail,
        Some(Entry::Missing(_)) => {
            "This CyberChef operation hasn't been ported yet, so it can't be added."
        }
        None => "",
    };
    let hint = |keys: &str, what: &str| {
        row()
            .gap(6.0)
            .items_center()
            .child(widgets::keycap(ui, keys, false))
            .child(caps(ui, what))
    };
    col()
        .px(16.0)
        .pt(12.0)
        .pb(12.0)
        .gap(12.0)
        .child(
            text(about)
                .font(theme::SMALL.lh(17.0))
                .color(l.ink2)
                .wrap()
                .max_lines(3)
                .h(51.0),
        )
        .child(
            row()
                .gap(16.0)
                .items_center()
                .child(hint("↑↓", "move"))
                .child(hint("↵", "run"))
                .child(hint("⌘D", "favourite"))
                .child(hint("esc", "close"))
                .child(spacer())
                .child(caps(ui, format!("{} shown", s.palette.hits.len()))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    static COMMANDS: &[Command] = &[Command {
        title: "Open file",
        detail: "",
        keys: "⌘O",
        run: |_, _| {},
    }];

    fn commands() -> Vec<&'static Command> {
        COMMANDS.iter().collect()
    }

    fn titles(query: &str, favourites: &[&str]) -> Vec<&'static str> {
        let favourites: Vec<String> = favourites.iter().map(|s| s.to_string()).collect();
        search(query, &favourites, &commands())
            .iter()
            .map(|h| h.entry.title())
            .collect()
    }

    #[test]
    fn an_empty_query_leads_with_favourites_then_commands() {
        let t = titles("", &["To Hex", "From Base64"]);
        assert_eq!(&t[..3], ["To Hex", "From Base64", "Open file"]);
        assert_eq!(
            t.iter().filter(|n| **n == "To Hex").count(),
            1,
            "a favourite is listed once"
        );
        assert!(t.len() <= MAX_HITS);
    }

    #[test]
    fn names_rank_above_descriptions() {
        let t = titles("base64", &[]);
        assert!(t[0].contains("Base64"), "{t:?}");
        let first_other = t
            .iter()
            .position(|n| !n.contains("Base64"))
            .unwrap_or(t.len());
        assert!(
            t[..first_other].iter().all(|n| n.contains("Base64")),
            "every Base64 name comes before the rest: {t:?}"
        );
    }

    #[test]
    fn initials_and_fragments_find_operations() {
        assert_eq!(titles("fb64", &[])[0], "From Base64");
        assert_eq!(titles("tohex", &[])[0], "To Hex");
        assert!(titles("url dec", &[]).contains(&"URL Decode"));
    }

    #[test]
    fn a_favourite_wins_a_tie() {
        let plain = titles("hex", &[]);
        let starred = titles("hex", &["From Hex"]);
        assert!(plain.contains(&"From Hex") && plain.contains(&"To Hex"));
        let pos = |t: &[&str], n: &str| t.iter().position(|x| *x == n).unwrap();
        assert!(pos(&starred, "From Hex") <= pos(&plain, "From Hex"));
    }

    #[test]
    fn commands_are_found_by_title() {
        assert!(titles("open", &[]).contains(&"Open file"));
    }

    #[test]
    fn unported_operations_are_listed_as_missing() {
        let all_ported = utilify_chef::catalog::CATEGORIES
            .iter()
            .flat_map(|(_, names)| names.iter())
            .all(|n| utilify_chef::find(n).is_some());
        if all_ported {
            return;
        }
        let name = utilify_chef::catalog::CATEGORIES
            .iter()
            .flat_map(|(_, names)| names.iter())
            .find(|n| utilify_chef::find(n).is_none())
            .unwrap();
        let hits = search(name, &[], &[]);
        assert!(
            hits.iter()
                .any(|h| matches!(h.entry, Entry::Missing(n) if n == *name)),
            "{name}"
        );
        // And never ahead of an operation that can be added.
        let first_missing = hits
            .iter()
            .position(|h| matches!(h.entry, Entry::Missing(_)))
            .unwrap();
        assert!(
            hits[first_missing..]
                .iter()
                .all(|h| matches!(h.entry, Entry::Missing(_)))
        );
    }

    #[test]
    fn nonsense_matches_nothing() {
        assert!(titles("qqqzzzxxx", &[]).is_empty());
    }
}
