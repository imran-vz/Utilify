//! Where the deck goes: centred under the status item, just below the menu
//! bar, kept on its display. In points from the display's top-left.

/// Points kept clear at the display's edges, and between item and deck.
const MARGIN: f64 = 8.0;
const GAP: f64 = 6.0;
/// The menu bar's height where no status item is there to measure.
const MENU_BAR: f64 = 24.0;

/// The status item on a display: its left edge, width and bottom edge.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub x: f64,
    pub w: f64,
    pub bottom: f64,
}

/// The deck's top-left on a display `screen_w` wide, for a deck `deck_w`
/// wide. Without an item to hang from (macOS hides the ones that don't fit
/// beside a notch) it goes to the top right, where status items live.
pub fn place(item: Option<Item>, screen_w: f64, deck_w: f64) -> (f64, f64) {
    let max = (screen_w - deck_w - MARGIN).max(MARGIN);
    match item {
        Some(i) => (
            (i.x + i.w / 2.0 - deck_w / 2.0).clamp(MARGIN, max).round(),
            (i.bottom + GAP).round(),
        ),
        None => (max.round(), MENU_BAR + GAP),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(x: f64) -> Option<Item> {
        Some(Item {
            x,
            w: 100.0,
            bottom: 37.0,
        })
    }

    #[test]
    fn centred_under_the_item() {
        assert_eq!(place(item(600.0), 1728.0, 400.0), (450.0, 43.0));
    }

    #[test]
    fn kept_on_the_display() {
        // Near the right edge the deck slides left to fit.
        assert_eq!(place(item(1650.0), 1728.0, 400.0).0, 1728.0 - 400.0 - 8.0);
        assert_eq!(place(item(0.0), 1728.0, 400.0).0, 8.0);
        // A deck wider than the display hugs the left margin.
        assert_eq!(place(item(600.0), 300.0, 400.0).0, 8.0);
    }

    #[test]
    fn top_right_without_an_item() {
        assert_eq!(place(None, 2560.0, 720.0), (2560.0 - 720.0 - 8.0, 30.0));
    }
}
