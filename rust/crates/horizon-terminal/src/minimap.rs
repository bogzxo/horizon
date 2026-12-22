//! The minimap down the right of a terminal, between its cells and its scroll bar: the code editor's for the
//! scrollback. Every row is a strip a couple of pixels tall with its words as little bars in the colours they start
//! in, the rows in sight under a lighter slider that is dragged to scroll, a click anywhere else brings that row to
//! the middle.
//!
//! This is the part of `TerminalView.Minimap` and `UIMinimap` of the C# terminal that doesn't draw: how big things
//! are on whole pixels, when the map comes up, which rows it shows, what a press and a drag on it mean, and how a
//! row's cells become bars. The pane draws what these say.

/// How wide the map is in the pane's units, and the gap between it and the cells.
pub const WIDTH: f32 = 80.0;
pub const GAP: f32 = 4.0;
/// The most columns of a row it draws.
pub const COLUMNS: usize = 240;
/// How many screens of rows have to have gone off the top before the map comes up. A terminal with a prompt and a few
/// lines in it has nothing to find one's way about in, and the map was a strip of nothing taking a dozen columns.
pub const AFTER_SCREENS: usize = 2;
/// How see-through a row's text is in it, and a background that isn't the terminal's.
pub const INK: f32 = 0.65;
pub const BACK: f32 = 0.4;
/// How tall a row is and how wide a character is, in units at 100%, before they are made whole pixels.
pub const ROW: f32 = 2.0;
pub const CHARACTER: f32 = 1.0;
/// How see-through the slider is, as it sits, and under the pointer or held.
pub const SLIDER: f32 = 0.12;
pub const SLIDER_LIT: f32 = 0.2;
/// How much of a bar's colour is drawn, the editor's.
pub const BAR_ALPHA: f32 = 0.42;

/// A length in units made a whole number of pixels, one at the least. A row two units tall slid by a bit of a pixel
/// every tick at 111%, and the whole map flashed as it scrolled.
#[must_use]
pub fn whole(units: f32, pixels_per_unit: f32) -> f32 {
    (units * pixels_per_unit).round().max(1.0) / pixels_per_unit
}

/// How tall a row is in units, a whole number of pixels.
#[must_use]
pub fn row(pixels_per_unit: f32) -> f32 {
    whole(ROW, pixels_per_unit)
}

/// A gap of a pixel between rows once they are three or more pixels tall, two pixels with one of them gap is a dotted
/// mess.
#[must_use]
pub fn gap(row: f32, pixels_per_unit: f32) -> f32 {
    if (row * pixels_per_unit).round() >= 3.0 {
        1.0 / pixels_per_unit
    } else {
        0.0
    }
}

/// How many whole rows a map scrolls for a share of the way down what it shows, so it is at its top with the text at
/// the top and at its bottom with the text at the bottom, none when all its rows fit.
#[must_use]
pub fn scrolled_rows(rows: usize, row: f32, height: f32, share: f32) -> usize {
    let fit = (height / row).max(0.0) as usize;
    if rows <= fit {
        0
    } else {
        ((rows - fit) as f32 * share.clamp(0.0, 1.0)).round() as usize
    }
}

/// Whether the history has earned the map. `earned` is whether it was before. Once it is, it stays until the history
/// is cleared: the map takes columns, and coming and going with every screenful would have the shell told of a new
/// width each time. A program on the other screen (an editor, a pager) has no history of its own, what was there
/// before it is still there after and so is the map.
#[must_use]
pub fn keeps_earned(earned: bool, scrollback: usize, screen_rows: usize, alternate: bool) -> bool {
    if earned {
        scrollback > 0 || alternate
    } else {
        scrollback > screen_rows * AFTER_SCREENS
    }
}

/// One run of a row drawn as one bar, from a column to the one after its last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bar<C> {
    pub from: usize,
    pub to: usize,
    pub colour: C,
}

/// What one cell of a row is in the map.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ink<C> {
    /// Nothing to see: a blank on the terminal's own background.
    Blank,
    /// A character, in its colour.
    Text(C),
    /// A blank on a background of its own, in that colour.
    Back(C),
}

/// The bars of a row of `columns` cells, `ink_at` saying what each is. A word is one bar in the colour it starts in,
/// the way the code editor's map has them, a blank cell ends it. A word of five colours was five bars and a line of
/// output a ragged comb. A run of a background goes on as long as the background does.
pub fn row_bars<C: Copy + PartialEq>(
    columns: usize,
    mut ink_at: impl FnMut(usize) -> Ink<C>,
) -> Vec<Bar<C>> {
    let columns = columns.min(COLUMNS);
    let mut bars = Vec::new();
    let mut x = 0;
    while x < columns {
        let (word, colour) = match ink_at(x) {
            Ink::Blank => {
                x += 1;
                continue;
            }
            Ink::Text(colour) => (true, colour),
            Ink::Back(colour) => (false, colour),
        };
        let mut end = x + 1;
        while end < columns {
            let more = match (ink_at(end), word) {
                (Ink::Text(_), true) => true,
                (Ink::Back(next), false) => next == colour,
                _ => false,
            };
            if !more {
                break;
            }
            end += 1;
        }
        bars.push(Bar {
            from: x,
            to: end,
            colour,
        });
        x = end;
    }
    bars
}

/// What a press on the map did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Press {
    /// The map has nothing to scroll (the alternate screen, no scrollback), the press is its own and does nothing.
    Nothing,
    /// The slider taken hold of where it is, at this many units down from the slider's top.
    Grab(f32),
    /// A row pressed outside the slider, brought to the middle, and the slider held by its middle from there.
    Scroll { top: usize, grab: f32 },
}

/// The map of a pane at one moment, for what a press or a drag on it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapView {
    /// How many rows of the whole there are, the scrollback and the screen.
    pub total_rows: usize,
    /// How many of them are the scrollback.
    pub scrollback: usize,
    /// How many rows the screen has.
    pub screen_rows: usize,
    /// Whether a program has the whole screen: the map shows the screen and has no slider.
    pub alternate: bool,
    /// How tall a row of the map is, in units, a whole number of pixels.
    pub row_height: f32,
    /// How tall the map is.
    pub height: f32,
}

impl MapView {
    /// The rows the map shows, the first and how many: the scrollback and the grid, or the grid alone.
    #[must_use]
    pub fn rows(&self) -> (usize, usize) {
        if self.alternate {
            (self.scrollback, self.screen_rows)
        } else {
            (0, self.total_rows)
        }
    }

    /// Whether there is a scrollback to go through, which is when it has a slider.
    #[must_use]
    pub fn scrolls(&self) -> bool {
        !self.alternate && self.scrollback > 0
    }

    /// How many whole rows the map is scrolled for where the view is, `top` being the first row of the whole at the
    /// top of the view: at its top with the view at the top and at its bottom with the view at the bottom.
    #[must_use]
    pub fn scrolled(&self, top: usize) -> usize {
        if !self.scrolls() {
            return 0;
        }
        scrolled_rows(
            self.rows().1,
            self.row_height,
            self.height,
            top as f32 / self.scrollback as f32,
        )
    }

    /// Where the slider's top is, in units down from the map's top, and how tall it is.
    #[must_use]
    pub fn slider(&self, top: usize) -> (f32, f32) {
        let scrolled = self.scrolled(top);
        (
            (top as f32 - scrolled as f32) * self.row_height,
            self.screen_rows as f32 * self.row_height,
        )
    }

    /// A press `down` units from the map's top. The row pressed outside the slider comes to the middle of the view
    /// (`top` of the view it is to have), and the slider is then held by its middle.
    #[must_use]
    pub fn press(&self, top: usize, down: f32) -> Press {
        if !self.scrolls() {
            return Press::Nothing;
        }
        let (slider_top, height) = self.slider(top);
        if down < slider_top || down > slider_top + height {
            let at = self.scrolled(top) as isize + (down / self.row_height) as isize;
            let to = (at - (self.screen_rows / 2) as isize).clamp(0, self.scrollback as isize);
            Press::Scroll {
                top: to as usize,
                grab: height * 0.5,
            }
        } else {
            Press::Grab(down - slider_top)
        }
    }

    /// The slider dragged to `down` units from the map's top while held `grab` down from its own: the `top` of the
    /// view it is then. Where the slider sits goes along with the view in a straight line.
    #[must_use]
    pub fn drag(&self, down: f32, grab: f32) -> Option<usize> {
        if !self.scrolls() {
            return None;
        }
        let wanted = down - grab;
        let at_bottom = (self.scrollback - self.scrolled(self.scrollback)) as f32 * self.row_height;
        Some(if at_bottom <= 0.0 {
            0
        } else {
            ((wanted / at_bottom).clamp(0.0, 1.0) * self.scrollback as f32).round() as usize
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(scrollback: usize, alternate: bool) -> MapView {
        MapView {
            total_rows: scrollback + 24,
            scrollback,
            screen_rows: 24,
            alternate,
            row_height: 2.0,
            height: 200.0,
        }
    }

    #[test]
    fn a_row_is_a_whole_number_of_pixels() {
        assert_eq!(row(1.0), 2.0);
        // 2 units at 111% is 2.22 pixels, two of them
        assert!((row(1.11) - 2.0 / 1.11).abs() < 1e-5);
        // 1.5 gives three
        assert!((row(1.5) * 1.5 - 3.0).abs() < 1e-5);
        assert_eq!(whole(0.1, 1.0), 1.0);
        assert_eq!(gap(2.0, 1.0), 0.0);
        assert!((gap(3.0, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_map_comes_up_after_two_screens_and_stays_until_the_history_is_cleared() {
        assert!(!keeps_earned(false, 48, 24, false));
        assert!(keeps_earned(false, 49, 24, false));
        // Once there, a screenful less doesn't take it away
        assert!(keeps_earned(true, 5, 24, false));
        assert!(!keeps_earned(true, 0, 24, false));
        // A program on the other screen has no history of its own
        assert!(keeps_earned(true, 0, 24, true));
        assert!(!keeps_earned(false, 0, 24, true));
    }

    #[test]
    fn the_map_scrolls_with_the_view_in_a_straight_line() {
        // 100 rows of a map 200 tall, 2 a row: 100 fit
        assert_eq!(scrolled_rows(100, 2.0, 200.0, 0.5), 0);
        // 400 of them, 100 fit
        assert_eq!(scrolled_rows(400, 2.0, 200.0, 0.0), 0);
        assert_eq!(scrolled_rows(400, 2.0, 200.0, 1.0), 300);
        assert_eq!(scrolled_rows(400, 2.0, 200.0, 0.5), 150);
        assert_eq!(scrolled_rows(400, 2.0, 200.0, 7.0), 300);

        let map = view(376, false);
        assert_eq!(map.scrolled(0), 0);
        assert_eq!(map.scrolled(376), 300);
        assert_eq!(map.rows(), (0, 400));
        let (slider_top, slider_height) = map.slider(376);
        assert_eq!(slider_top, 76.0 * 2.0);
        assert_eq!(slider_height, 48.0);
        assert_eq!(view(376, true).rows(), (376, 24));
    }

    #[test]
    fn a_press_outside_the_slider_brings_that_row_to_the_middle() {
        let map = view(376, false);
        // The view at the bottom, the map scrolled 300 rows, the slider at 152..200. A press at the top of the map is
        // the row 301 of the whole, a half screen above is the top of the view
        match map.press(376, 2.0) {
            Press::Scroll { top, grab } => {
                assert_eq!(top, 300 + 1 - 12);
                assert_eq!(grab, 24.0);
            }
            other => panic!("{other:?}"),
        }
        // A press a bit under the middle of the map: row 50 of the 300 scrolled, minus half a screen
        match map.press(376, 100.0) {
            Press::Scroll { top, .. } => assert_eq!(top, 300 + 50 - 12),
            other => panic!("{other:?}"),
        }
        // On the slider, held where it was pressed
        assert_eq!(map.press(376, 160.0), Press::Grab(8.0));
    }

    #[test]
    fn a_press_with_nothing_to_scroll_is_its_own_and_does_nothing() {
        assert_eq!(view(0, false).press(0, 10.0), Press::Nothing);
        assert_eq!(view(376, true).press(0, 10.0), Press::Nothing);
        assert_eq!(view(376, true).drag(10.0, 0.0), None);
        assert_eq!(view(376, true).scrolled(100), 0);
    }

    #[test]
    fn dragging_the_slider_to_either_end_goes_to_either_end() {
        let map = view(376, false);
        // Held by its middle and taken to the bottom of the map, 200 down
        assert_eq!(map.drag(200.0, 24.0), Some(376));
        // And to the top
        assert_eq!(map.drag(0.0, 24.0), Some(0));
        assert_eq!(map.drag(-50.0, 24.0), Some(0));
        // Halfway along its travel is half the scrollback
        let travel = (376 - map.scrolled(376)) as f32 * 2.0;
        assert_eq!(map.drag(travel / 2.0 + 24.0, 24.0), Some(188));
    }

    #[test]
    fn bars_are_words_in_the_colour_they_start_in_and_runs_of_a_background() {
        // "ab  cd" with a background run after it
        let cells = [
            Ink::Text(1),
            Ink::Text(2),
            Ink::Blank,
            Ink::Blank,
            Ink::Text(3),
            Ink::Text(3),
            Ink::Back(9),
            Ink::Back(9),
            Ink::Back(8),
            Ink::Text(5),
        ];
        let bars = row_bars(cells.len(), |x| cells[x]);
        assert_eq!(
            bars,
            vec![
                Bar {
                    from: 0,
                    to: 2,
                    colour: 1
                },
                Bar {
                    from: 4,
                    to: 6,
                    colour: 3
                },
                Bar {
                    from: 6,
                    to: 8,
                    colour: 9
                },
                Bar {
                    from: 8,
                    to: 9,
                    colour: 8
                },
                Bar {
                    from: 9,
                    to: 10,
                    colour: 5
                },
            ]
        );
    }

    #[test]
    fn a_row_has_no_more_bars_than_the_most_columns() {
        let bars = row_bars(1000, |_| Ink::Text(1u8));
        assert_eq!(
            bars,
            vec![Bar {
                from: 0,
                to: COLUMNS,
                colour: 1
            }]
        );
        assert!(row_bars(0, |_| Ink::Text(1u8)).is_empty());
        assert!(row_bars(10, |_| Ink::<u8>::Blank).is_empty());
    }
}
