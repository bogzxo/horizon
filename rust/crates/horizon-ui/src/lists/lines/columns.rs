//! Columns after the names, for lines that say the same things of each other, such as the kind and the tags of every place in a scene.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::{LineList, ListLine};
use crate::Theme;
use crate::look::{Ink, line, parts, space, text};
use crate::theme::Tone;

/// A column of a [`LineList`] after the one with the names.
#[derive(Clone, Debug, PartialEq)]
pub struct LineColumn {
    pub title: String,
    /// How much of the width it has, from 0 to 1. The names have what the columns leave.
    pub share: f32,
}

impl LineColumn {
    pub fn new(title: impl Into<String>, share: f32) -> Self {
        Self { title: title.into(), share }
    }
}

/// What a line has in one of the columns.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineCell {
    /// Short names on a ground of their own. Those without room are left out.
    pub labels: Vec<(String, Ink)>,
    pub says: String,
    pub tone: Tone,
    /// More about it. Without that the tooltip has the words, where they are cut.
    pub tip: String,
}

impl LineCell {
    pub fn new(says: impl Into<String>) -> Self {
        Self { says: says.into(), ..Self::default() }
    }

    #[must_use]
    pub const fn in_tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    #[must_use]
    pub fn with_tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }

    #[must_use]
    pub fn with_labels(mut self, labels: Vec<(String, Ink)>) -> Self {
        self.labels = labels;
        self
    }

    /// All of it as one text.
    fn said(&self) -> String {
        let labels = self.labels.iter().map(|(label, _)| label.as_str());
        let words = labels.chain([self.says.as_str()]).filter(|words| !words.is_empty());
        words.collect::<Vec<_>>().join(", ")
    }
}

/// What the columns say of a line, each with its title.
pub(super) fn aloud(columns: &[LineColumn], cells: &[LineCell]) -> impl Iterator<Item = String> {
    let said = columns.iter().zip(cells).map(|(column, cell)| (&column.title, cell.said()));
    said.filter(|(_, said)| !said.is_empty()).map(|(title, said)| format!("{title} {said}"))
}

impl LineList {
    /// Gives it columns after the names, whose titles stand above the lines while these go past. `names` is the title of the first
    /// column. Without any column there are no titles.
    pub fn set_columns(&mut self, names: &str, columns: &[LineColumn]) {
        if self.columns != columns {
            self.columns = columns.to_vec();
        }
        if self.names != names {
            names.clone_into(&mut self.names);
        }
    }

    /// How much of the height the titles take.
    pub(super) const fn titles_high(&self) -> f32 {
        if self.columns.is_empty() { 0.0 } else { self.row }
    }

    /// Where the lines are.
    pub(super) fn below_titles(&self, bounds: Rect) -> Rect {
        let high = self.titles_high().min(bounds.height);
        Rect::new(bounds.x, bounds.y + high, bounds.width, bounds.height - high)
    }

    /// The part of a line that has its name, and the icons that do something with it.
    pub(super) fn named(&self, place: Rect) -> Rect {
        let rest: f32 = self.columns.iter().map(|column| column.share).sum();
        Rect::new(place.x, place.y, (place.width * (1.0 - rest)).round().max(0.0), place.height)
    }

    /// The columns of a line, each with the room for what is in it.
    fn cells(&self, place: Rect) -> impl Iterator<Item = Rect> {
        let mut x = self.named(place).right();
        self.columns.iter().map(move |column| {
            let (from, wide) = (x, place.width * column.share);
            x += wide;
            Rect::new(from.round() + space::INNER, place.y, (wide - space::INNER * 2.0).max(0.0), place.height)
        })
    }

    pub(super) fn paint_titles(&self, canvas: &mut Canvas, font: &Font, t: &Theme, bounds: Rect) {
        if self.columns.is_empty() {
            return;
        }
        let high = self.titles_high();
        let place = Rect::new(bounds.x + space::NEAR, bounds.y, (bounds.width - space::NEAR * 2.0).max(0.0), high);
        let mut names = self.named(place);
        (names.x, names.width) = (names.x + space::INNER, (names.width - space::INNER * 2.0).max(0.0));
        parts::word(canvas, font, names, &self.names, text::SIDE, t.quiet());
        for (column, area) in self.columns.iter().zip(self.cells(place)) {
            parts::word(canvas, font, area, &column.title, text::SIDE, t.quiet());
        }
        parts::rule(canvas, t, bounds.x, bounds.y + high - line::THIN, bounds.width);
    }

    pub(super) fn paint_cells(&self, canvas: &mut Canvas, (font, t): (&Font, &Theme), line: &ListLine, place: Rect, is_chosen: bool) {
        let strength = line.strength.strength();
        for (cell, mut area) in line.cells.iter().zip(self.cells(place)) {
            for (label, by) in &cell.labels {
                let wide = Self::label_width(font, label);
                if wide > area.width {
                    break;
                }
                Self::paint_label(canvas, (font, t), Vec2::new(area.x, area.center().y), wide, label, *by);
                let taken = wide + space::NEAR;
                (area.x, area.width) = (area.x + taken, (area.width - taken).max(0.0));
            }
            let ink = if is_chosen && cell.tone == Tone::Neutral { t.chosen_ink() } else { t.ink_of(cell.tone) };
            parts::word(canvas, font, area, &cell.says, text::SIDE, ink.with_alpha(ink.a * strength));
        }
    }

    /// What there is to know about the cell at a point, or all of it where it is cut.
    pub(super) fn cell_tip(&self, place: Rect, line: &ListLine, point: Vec2) -> Option<String> {
        let (cell, area) = line.cells.iter().zip(self.cells(place)).find(|(_, area)| area.contains(point))?;
        if !cell.tip.is_empty() {
            return Some(cell.tip.clone());
        }
        let font = Font::ui();
        let labels: f32 = cell.labels.iter().map(|(label, _)| Self::label_width(&font, label) + space::NEAR).sum();
        let is_cut = labels + font.measure(&cell.says, text::SIDE).x > area.width + 0.5;
        is_cut.then(|| cell.said())
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::Widget;
    use crate::lists::LineSource;

    struct Many;

    impl LineSource for Many {
        fn count(&self) -> usize {
            10_000
        }

        fn line(&self, at: usize) -> ListLine {
            let kind = LineCell::new("SpawnPoint").with_tip("A place to start");
            let tags = LineCell::default().with_labels(vec![("night".to_owned(), Ink::default())]);
            ListLine { name: format!("P{at}"), cells: vec![kind, tags], ..ListLine::default() }
        }
    }

    fn list() -> LineList {
        let mut list = LineList::new("");
        list.set_source(Rc::new(Many));
        list.set_columns("Name", &[LineColumn::new("Type", 0.25), LineColumn::new("Tags", 0.25)]);
        list
    }

    #[test]
    fn the_titles_stay_while_the_lines_go_past() {
        let mut list = list();
        let bounds = Rect::new(0.0, 0.0, 400.0, 200.0);
        let high = list.titles_high();
        assert_eq!(list.at(bounds, Vec2::new(20.0, high * 0.5)), None, "a title is no line");
        assert_eq!(list.at(bounds, Vec2::new(20.0, high + 1.0)), Some(0));
        list.scroll_lines(5.0);
        assert_eq!(list.at(bounds, Vec2::new(20.0, high * 0.5)), None);
        assert_eq!(list.at(bounds, Vec2::new(20.0, high + 1.0)), Some(5));
        // No more lines are made than there is room for.
        let most = (bounds.height / high) as usize + 1;
        assert!(list.in_sight(bounds).count() <= most);
    }

    #[test]
    fn a_line_says_what_is_in_its_columns() {
        let list = list();
        let bounds = Rect::new(0.0, 0.0, 400.0, 200.0);
        let node = list.access_node(bounds).expect("a list");
        let said = node.children[0].description.as_str();
        assert_eq!(said, "Kind SpawnPoint, Tags night");
        let place = list.place(bounds, 0);
        let kind = list.cells(place).next().expect("a column");
        assert_eq!(list.tooltip_at(bounds, kind.center()).as_deref(), Some("A place to start"));
        // The name ends where the columns begin.
        assert!(list.named(place).right() <= kind.x);
    }
}
