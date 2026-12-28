//! A list to pick from that opens at a button or a field: entries with a sign, a check or a thumbnail before their name, headings,
//! and more than one column when it is long. With a field above it, it is searched by typing.
use std::cell::Cell;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, OFF, State, corner, height, icon, line, space, text};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// How wide a list is that has only short entries, and how wide one with long ones may get.
const NARROW: f32 = 200.0;
const WIDE: f32 = 560.0;
const COLUMNS: usize = 3;

/// What stands before the name of an entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum PickSign {
    #[default]
    None,
    Icon(Icon),
    /// It holds, or it doesn't, or it does for some of what is chosen.
    Check(Option<bool>),
    /// Something that whoever has the list draws there, such as a thumbnail.
    Own,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Entry,
    Heading,
    Note,
}

/// One line of a [`PickList`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickRow {
    pub name: String,
    /// Quiet behind the name, such as the folder of a file.
    pub place: String,
    /// Quiet at the right end: a count, or the keys that do the same.
    pub end: String,
    pub sign: PickSign,
    /// Buttons at the right end, each an icon with what it does.
    pub buttons: Vec<(Icon, &'static str)>,
    /// Why it can't be picked now.
    pub why: Option<String>,
    kind: Kind,
}

impl PickRow {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), ..Self::default() }
    }

    /// A line over the entries that belong together.
    #[must_use]
    pub fn heading(name: impl Into<String>) -> Self {
        Self { kind: Kind::Heading, ..Self::new(name) }
    }

    /// A line that only says something.
    #[must_use]
    pub fn note(name: impl Into<String>) -> Self {
        Self { kind: Kind::Note, ..Self::new(name) }
    }

    #[must_use]
    pub const fn with_sign(mut self, sign: PickSign) -> Self {
        self.sign = sign;
        self
    }

    #[must_use]
    pub fn with_place(mut self, place: impl Into<String>) -> Self {
        self.place = place.into();
        self
    }

    #[must_use]
    pub fn with_end(mut self, end: impl Into<String>) -> Self {
        self.end = end.into();
        self
    }

    #[must_use]
    pub fn with_buttons(mut self, buttons: Vec<(Icon, &'static str)>) -> Self {
        self.buttons = buttons;
        self
    }

    #[must_use]
    pub fn unless(mut self, why: Option<String>) -> Self {
        self.why = why;
        self
    }

    /// Whether it is picked, and not a heading or a note.
    #[must_use]
    pub const fn is_entry(&self) -> bool {
        matches!(self.kind, Kind::Entry)
    }

    fn buttons_wide(&self, row: f32) -> f32 {
        row * self.buttons.len() as f32
    }
}

/// A part of a list that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickPart {
    Row(usize),
    /// A button of a row, counted from the right end.
    Button(usize, usize),
}

/// Where everything stands in a list with these bounds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PickPlaces {
    pub title: Option<Rect>,
    /// The field to type in.
    pub field: Option<Rect>,
    /// Those of the rows that have room, in their order.
    pub rows: Vec<Rect>,
    /// The line that says how many have none, and their number.
    pub rest: Option<(Rect, usize)>,
}

/// The list itself. Its bounds are those of its plate, which [`PickList::beside`] finds.
///
/// A press on an entry or Enter is [`Action::Selected`]. A press on a button of a row is told by [`PickList::pressed`].
#[derive(Debug, Default)]
pub struct PickList {
    pub rows: Vec<PickRow>,
    /// What is typed in the field, over it. Empty when the entries say it.
    pub title: String,
    /// Whether it has a field above its rows, which whoever has the list draws and types in.
    pub has_field: bool,
    /// The row that Enter takes.
    pub at: Option<usize>,
    /// Where the pointer is.
    pub over: Option<Vec2>,
    /// How high a row is, from the density of the theme.
    pub row_height: f32,
    pressed: Cell<Option<PickPart>>,
}

impl PickList {
    #[must_use]
    pub fn new(rows: Vec<PickRow>, row_height: f32) -> Self {
        Self { rows, row_height, ..Self::default() }
    }

    /// The part above the rows.
    fn head(&self) -> f32 {
        if !self.has_field {
            return 0.0;
        }
        let title = if self.title.is_empty() { 0.0 } else { self.row_height };
        let rule = if self.rows.is_empty() { 0.0 } else { line::THIN };
        title + height::BUTTON + space::INNER * 2.0 + rule
    }

    fn indent(&self) -> f32 {
        let has_signs = self.rows.iter().any(|row| row.sign != PickSign::None);
        if has_signs { icon::USUAL + space::INNER } else { 0.0 }
    }

    fn row_width(&self, font: &Font, row: &PickRow) -> f32 {
        let small = |said: &str| if said.is_empty() { 0.0 } else { font.measure(said, text::SIDE).x + space::EDGE };
        let before = if row.is_entry() { self.indent() } else { 0.0 };
        let words = font.measure(&row.name, text::NAME).x + small(&row.place) + small(&row.end);
        words + before + row.buttons_wide(self.row_height) + (space::INNER + space::TIGHT) * 2.0
    }

    /// How large it is with at most `room`, and no narrower than `least`.
    fn size(&self, font: &Font, room: Vec2, least: f32) -> Vec2 {
        let row = self.row_height.max(1.0);
        let head = self.head();
        let most = ((room.y - head - space::TIGHT * 2.0) / row).floor().max(1.0) as usize;
        let columns = self.rows.len().div_ceil(most).clamp(1, COLUMNS);
        // Only those that are shown count.
        let rest = self.rows.len().saturating_sub(most * columns);
        let rest = if rest > 0 { self.row_width(font, &PickRow::note(self.said_of_rest(rest + 1))) } else { 0.0 };
        let wide = self.rows.iter().take(most * columns).map(|one| self.row_width(font, one));
        let wanted = wide.fold(NARROW.max(least).max(rest), f32::max);
        let wide = wanted.min(WIDE).min(room.x / columns as f32).ceil();
        let lines = self.rows.len().min(most);
        let list = if lines == 0 { 0.0 } else { space::TIGHT * 2.0 + lines as f32 * row };
        Vec2::new(wide * columns as f32, head + list)
    }

    /// Where its plate goes when `button` opens it: below, or above where there is more room, and inside `area` always.
    #[must_use]
    pub fn beside(&self, font: &Font, button: Rect, area: Rect) -> Rect {
        let edge = space::INNER;
        let below = area.bottom() - edge - button.bottom() - space::TIGHT;
        let above = button.y - space::TIGHT - area.y - edge;
        let wide = area.width - edge * 2.0;
        let whole = self.head() + space::TIGHT * 2.0 + self.rows.len() as f32 * self.row_height;
        let goes_up = below < above && whole > below;
        let size = self.size(font, Vec2::new(wide, if goes_up { above } else { below }), button.width);
        let x = button.x.min(area.right() - edge - size.x).max(area.x + edge);
        let y = if goes_up { button.y - space::TIGHT - size.y } else { button.bottom() + space::TIGHT };
        Rect::new(x, y, size.x, size.y)
    }

    #[must_use]
    pub fn places(&self, bounds: Rect) -> PickPlaces {
        let mut places = PickPlaces::default();
        let row = self.row_height.max(1.0);
        if self.has_field {
            let inside = bounds.width - space::INNER * 2.0;
            let mut top = bounds.y + space::INNER;
            if !self.title.is_empty() {
                places.title = Some(Rect::new(bounds.x + space::INNER, top - space::TIGHT, inside, row));
                top += row;
            }
            places.field = Some(Rect::new(bounds.x + space::INNER, top, inside, height::BUTTON));
        }
        let from = bounds.y + self.head() + space::TIGHT;
        let lines = ((bounds.bottom() - space::TIGHT - from) / row + 0.01).floor().max(1.0) as usize;
        let columns = self.rows.len().div_ceil(lines).clamp(1, COLUMNS);
        let wide = bounds.width / columns as f32;
        let place = |at: usize| {
            let x = bounds.x + (at / lines) as f32 * wide + space::TIGHT;
            Rect::new(x, from + (at % lines) as f32 * row, wide - space::TIGHT * 2.0, row)
        };
        let room = lines * columns;
        let shown = if self.rows.len() > room { room - 1 } else { self.rows.len() };
        places.rows = (0..shown).map(place).collect();
        places.rest = (shown < self.rows.len()).then(|| (place(shown), self.rows.len() - shown));
        places
    }

    /// The buttons at the end of a row, from the right.
    fn button_places(&self, at: usize, place: Rect) -> impl Iterator<Item = Rect> + use<> {
        let count = self.rows[at].buttons.len();
        (0..count).map(move |nth| Rect::new(place.right() - place.height * (nth + 1) as f32, place.y, place.height, place.height))
    }

    /// What is at a point.
    #[must_use]
    pub fn part_at(&self, places: &PickPlaces, point: Vec2) -> Option<PickPart> {
        let at = places.rows.iter().position(|place| place.contains(point)).filter(|&at| self.rows[at].is_entry())?;
        let button = self.button_places(at, places.rows[at]).position(|place| place.contains(point));
        Some(button.map_or(PickPart::Row(at), |nth| PickPart::Button(at, nth)))
    }

    /// Every part that can be pressed, with its place. The buttons of a row come after it, since they stand on it.
    pub fn parts<'a>(&'a self, places: &'a PickPlaces) -> impl Iterator<Item = (PickPart, Rect)> + 'a {
        let entries = places.rows.iter().enumerate().filter(|&(at, _)| self.rows[at].is_entry());
        entries.flat_map(|(at, &place)| {
            let buttons = self.button_places(at, place).enumerate().map(move |(nth, place)| (PickPart::Button(at, nth), place));
            std::iter::once((PickPart::Row(at), place)).chain(buttons)
        })
    }

    /// The entry after or before `at` among the first `shown` rows, round the end.
    #[must_use]
    pub fn step(&self, at: Option<usize>, down: bool, shown: usize) -> Option<usize> {
        let end = shown.min(self.rows.len());
        let is_entry = |at: &usize| self.rows[*at].is_entry();
        if down {
            (at.map_or(0, |at| at + 1)..end).chain(0..end).find(is_entry)
        } else {
            (0..at.unwrap_or(0).min(end)).rev().chain((0..end).rev()).find(is_entry)
        }
    }

    /// The button of a row that was pressed since the last call.
    pub fn pressed(&self) -> Option<PickPart> {
        self.pressed.take()
    }

    /// Draws it. `own` draws the signs that are [`PickSign::Own`], each with the number of its row.
    pub fn paint_with(&self, ctx: &mut Paint<'_>, mut own: impl FnMut(&mut Paint<'_>, usize, Rect)) {
        let (bounds, t) = (ctx.bounds, ctx.theme);
        let places = self.places(bounds);
        parts::plate(ctx.canvas, t, bounds);
        if let Some(title) = places.title {
            parts::word(ctx.canvas, parts::bold(), title, &self.title, text::NAME, t.ink());
        }
        if self.has_field && !self.rows.is_empty() {
            parts::rule(ctx.canvas, t, bounds.x, bounds.y + self.head() - line::THIN, bounds.width);
        }
        let indent = self.indent();
        for (at, (row, &place)) in self.rows.iter().zip(&places.rows).enumerate() {
            let inside = Rect::new(place.x + space::INNER, place.y, (place.width - space::INNER * 2.0).max(0.0), place.height);
            if !row.is_entry() {
                // At the top it is what the list is about.
                let is_first = at == 0 && row.kind == Kind::Heading;
                let (px, ink) = if is_first { (text::NAME, t.ink()) } else { (text::SIDE, t.quiet()) };
                parts::word(ctx.canvas, ctx.font, inside, &row.name, px, ink);
                continue;
            }
            let is_over = self.over.is_some_and(|point| place.contains(point));
            if self.at == Some(at) || is_over {
                ctx.canvas.rounded_rect(place, corner::FIELD, t.filled());
            }
            let faint = if row.why.is_some() { OFF } else { 1.0 };
            let sign = Rect::new(inside.x, place.y, icon::USUAL, place.height);
            match row.sign {
                PickSign::Icon(icon) => parts::sign(ctx.canvas, sign, icon, icon::USUAL, t.quiet().with_alpha(faint)),
                PickSign::Check(Some(true)) => parts::sign(ctx.canvas, sign, Icon::CHECK, icon::USUAL, t.chosen_ink()),
                PickSign::Check(None) => parts::sign(ctx.canvas, sign, Icon::DASH, icon::USUAL, t.chosen_ink()),
                PickSign::Check(Some(false)) | PickSign::None => {}
                PickSign::Own => own(ctx, at, sign),
            }
            let mut words = Rect::new(inside.x + indent, place.y, (inside.width - indent - row.buttons_wide(place.height)).max(0.0), place.height);
            if !row.end.is_empty() {
                let from = parts::word_at_end(ctx.canvas, ctx.font, words, &row.end, text::SIDE, t.quiet().with_alpha(faint));
                words.width = (from - space::INNER - words.x).max(0.0);
            }
            // The name first, so that it is never the part cut off.
            let end = parts::word(ctx.canvas, ctx.font, words, &row.name, text::NAME, t.ink().with_alpha(faint)) + space::INNER;
            if !row.place.is_empty() && end < words.right() {
                let rest = Rect::new(end, words.y, words.right() - end, words.height);
                parts::word(ctx.canvas, ctx.font, rest, &row.place, text::SIDE, t.quiet().with_alpha(faint));
            }
            for ((icon, _), area) in row.buttons.iter().zip(self.button_places(at, place)) {
                let state = State::over(self.over.is_some_and(|point| area.contains(point)));
                parts::button(ctx.canvas, ctx.font, t, area, Face::icon(*icon), Variant::Ghost, state);
            }
        }
        if let Some((place, count)) = places.rest {
            let inside = Rect::new(place.x + space::INNER, place.y, (place.width - space::INNER * 2.0).max(0.0), place.height);
            parts::word(ctx.canvas, ctx.font, inside, &self.said_of_rest(count), text::SIDE, t.quiet());
        }
    }

    /// What stands in place of the rows that have no room.
    #[must_use]
    pub fn said_of_rest(&self, count: usize) -> String {
        if self.has_field {
            format!("{count} more, type a part of the name")
        } else {
            format!("{count} more that have no room")
        }
    }
}

impl Widget for PickList {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(bounds);
        let all = self.rows.iter().filter(|row| row.is_entry()).count();
        let mut nth = 0;
        let mut rows = Vec::with_capacity(places.rows.len());
        for (at, (row, &place)) in self.rows.iter().zip(&places.rows).enumerate() {
            if !row.is_entry() {
                rows.push(AccessNode::new(Role::Label, row.name.as_str(), place));
                continue;
            }
            let buttons = row.buttons.iter().zip(self.button_places(at, place));
            let buttons = buttons.map(|((_, what), area)| AccessNode::new(Role::Button, format!("{what} {}", row.name), area));
            let mut node = AccessNode::new(Role::MenuItem, row.name.as_str(), place)
                .with_value(row.end.as_str())
                .describing(row.why.as_deref().unwrap_or(&row.place))
                .disabled(row.why.is_some())
                .selected(self.at == Some(at))
                .placed(nth, all)
                .with_children(buttons);
            if let PickSign::Check(is_on) = row.sign {
                node.role = Role::MenuItemCheckBox;
                node = if let Some(is_on) = is_on { node.checked(is_on) } else { node.with_value("some") };
            }
            nth += 1;
            rows.push(node);
        }
        let rest = places.rest.map(|(place, count)| AccessNode::new(Role::Label, self.said_of_rest(count), place));
        let name = if self.title.is_empty() { "List" } else { &self.title };
        Some(AccessNode::new(Role::Menu, name, bounds).with_children(rows.into_iter().chain(rest)))
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        self.size(font, available, 0.0)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let part = self.part_at(&self.places(bounds), point);
        Some(if part.is_some() { Cursor::Pointer } else { Cursor::Default })
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        match self.part_at(&self.places(bounds), point)? {
            PickPart::Row(at) => self.rows[at].why.clone(),
            PickPart::Button(at, nth) => Some(self.rows[at].buttons[nth].1.to_owned()),
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.paint_with(ctx, |_, _, _| {});
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let places = self.places(ctx.bounds);
        let picks = |list: &Self, at: usize| list.rows.get(at).is_some_and(|row| row.is_entry() && row.why.is_none());
        match &event.event {
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Move => {
                let was = self.over.replace(pointer.position).and_then(|point| self.part_at(&places, point));
                if self.part_at(&places, pointer.position) != was {
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(pointer) if pointer.phase == Phase::Down && pointer.button == MouseButton::Left => {
                match self.part_at(&places, pointer.position) {
                    Some(PickPart::Row(at)) if picks(self, at) => ctx.emit(Action::Selected(at)),
                    Some(part @ PickPart::Button(..)) => {
                        self.pressed.set(Some(part));
                        ctx.emit(Action::Pressed);
                    }
                    _ if ctx.bounds.contains(pointer.position) => {}
                    _ => return,
                }
                ctx.consume();
            }
            InputEvent::Key { key, down: true, .. } => {
                match key {
                    Key::Down => self.at = self.step(self.at, true, places.rows.len()),
                    Key::Up => self.at = self.step(self.at, false, places.rows.len()),
                    Key::Enter | Key::KeypadEnter => match self.at.filter(|&at| picks(self, at)) {
                        Some(at) => ctx.emit(Action::Selected(at)),
                        None => return,
                    },
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: f32 = 28.0;
    const WINDOW: Rect = Rect::new(0.0, 0.0, 1000.0, 600.0);

    fn list(count: usize) -> PickList {
        PickList::new((0..count).map(|at| PickRow::new(format!("entry {at}"))).collect(), ROW)
    }

    #[test]
    fn it_opens_below_its_button_or_above_where_there_is_more_room() {
        let font = Font::ui();
        let list = list(10);
        let low = Rect::new(20.0, 540.0, 60.0, 30.0);
        let plate = list.beside(&font, Rect::new(20.0, 10.0, 260.0, 30.0), WINDOW);
        assert_eq!((plate.x, plate.y, plate.width), (20.0, 40.0 + space::TIGHT, 260.0), "as wide as its button at the least");
        assert_eq!(list.places(plate).rows.len(), 10);
        assert_eq!(list.beside(&font, low, WINDOW).bottom(), low.y - space::TIGHT);
        let right = list.beside(&font, Rect::new(980.0, 10.0, 20.0, 30.0), WINDOW);
        assert!(right.right() <= WINDOW.right() - space::INNER);
    }

    #[test]
    fn a_long_list_has_columns_and_says_how_many_more_there_are() {
        let font = Font::ui();
        let button = Rect::new(20.0, 10.0, 60.0, 30.0);
        let two = list(30);
        let places = two.places(two.beside(&font, button, WINDOW));
        assert_eq!((places.rows.len(), places.rest), (30, None));
        assert!(places.rows[29].x > places.rows[0].right(), "it goes on beside the first column");

        let mut long = list(500);
        long.has_field = true;
        let plate = long.beside(&font, button, WINDOW);
        let places = long.places(plate);
        let (rest, count) = places.rest.expect("a line for the others");
        assert_eq!(places.rows.len() + count, 500);
        assert!(plate.contains(rest.center()) && WINDOW.contains(plate.max()));
        assert!(places.field.is_some_and(|field| field.bottom() < places.rows[0].y));
        assert_eq!(long.said_of_rest(count), format!("{count} more, type a part of the name"));
    }

    #[test]
    fn the_keys_leave_out_headings_and_go_round() {
        let rows = vec![PickRow::heading("Scenes"), PickRow::new("Yard"), PickRow::note("and"), PickRow::new("Mill")];
        let list = PickList::new(rows, ROW);
        assert_eq!(list.step(None, true, 4), Some(1));
        assert_eq!(list.step(Some(1), true, 4), Some(3));
        assert_eq!(list.step(Some(3), true, 4), Some(1));
        assert_eq!(list.step(Some(1), false, 4), Some(3));
        assert_eq!(list.step(Some(1), true, 3), Some(1), "what isn't shown isn't reached");
        assert_eq!(PickList::default().step(None, true, 0), None);
    }

    #[test]
    fn it_says_what_is_in_it() {
        let rows = vec![
            PickRow::new("Grid").with_sign(PickSign::Check(Some(true))),
            PickRow::new("Player").with_sign(PickSign::Check(None)),
            PickRow::new("Yard").with_place("scenes").with_buttons(vec![(Icon::TRASH, "Delete"), (Icon::EDIT, "Rename")]),
            PickRow::new("Mill").unless(Some("It is from another version".to_owned())),
        ];
        let list = PickList::new(rows, ROW);
        let plate = list.beside(&Font::ui(), Rect::new(0.0, 0.0, 30.0, 30.0), WINDOW);
        let node = list.access_node(plate).expect("a menu");
        assert!(node.nameless().is_empty());
        let [grid, player, yard, mill] = &node.children[..] else { panic!("four entries") };
        assert_eq!((grid.is_checked, player.value.as_str()), (Some(true), "some"));
        assert_eq!(yard.children.iter().map(|button| button.name.as_str()).collect::<Vec<_>>(), ["Delete Yard", "Rename Yard"]);
        assert!(mill.is_disabled && mill.place == Some((3, 4)));

        let places = list.places(plate);
        let end = places.rows[2].right() - 4.0;
        assert_eq!(list.part_at(&places, Vec2::new(end, places.rows[2].center().y)), Some(PickPart::Button(2, 0)));
        assert_eq!(list.tooltip_at(plate, places.rows[3].center()).as_deref(), Some("It is from another version"));
    }
}
