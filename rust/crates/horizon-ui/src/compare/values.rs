//! What changed in a file by its values and not by its lines, such as those of a scene.

use std::collections::HashMap;

use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::Key;

use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, corner, line, parts, space, text};
use crate::theme::Tone;
use crate::widget::Paint;

const ROW: f32 = 28.0;
const SWATCH: f32 = 14.0;

/// A value that is another one now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ValueChange {
    /// What it is a value of, such as an entity. The changes of one stand below its name.
    pub of: String,
    pub name: String,
    pub before: String,
    pub now: String,
    /// The colors that the two values are, shown beside them.
    pub colors: [Option<Color>; 2],
    /// Says more about it while the pointer is on it.
    pub tip: Option<String>,
}

enum Row {
    Of(String),
    /// Which of the changes it is.
    Change(usize),
}

#[derive(Default)]
pub(super) struct Values {
    /// They are on screen in place of the lines, if there are any.
    pub on: bool,
    pub changes: Vec<ValueChange>,
    rows: Vec<Row>,
    scroll: f32,
}

impl Values {
    pub fn shows(&self) -> bool {
        self.on && !self.changes.is_empty()
    }

    pub fn set(&mut self, changes: Vec<ValueChange>) {
        self.rows = rows(&changes);
        self.changes = changes;
    }

    pub fn scroll_by(&mut self, pixels: f32, room: f32) {
        let most = (self.rows.len() as f32 * ROW - room).max(0.0);
        self.scroll = (self.scroll - pixels).clamp(0.0, most);
    }

    /// Whether it is one of the keys that go through a text.
    pub fn key(&mut self, key: Key, room: f32) -> bool {
        let page = (room - ROW).max(ROW);
        let by = match key {
            Key::Up => ROW,
            Key::Down => -ROW,
            Key::PageUp => page,
            Key::PageDown => -page,
            Key::Home => f32::INFINITY,
            Key::End => f32::NEG_INFINITY,
            _ => return false,
        };
        self.scroll_by(by, room);
        true
    }

    pub fn tip_at(&self, y: f32) -> Option<String> {
        match self.rows.get(((y + self.scroll) / ROW) as usize)? {
            Row::Change(at) => self.changes[*at].tip.clone(),
            Row::Of(_) => None,
        }
    }

    /// The rows in view as data.
    pub fn aloud(&self, body: Rect) -> AccessNode {
        let first = (self.scroll / ROW) as usize;
        let shown = (body.height / ROW) as usize + 2;
        let rows = self.rows.iter().enumerate().skip(first).take(shown);
        let rows = rows.map(|(at, row)| {
            let y = body.y + at as f32 * ROW - self.scroll;
            let place = Rect::new(body.x, y, body.width, ROW);
            let node = match row {
                Row::Of(name) => AccessNode::new(Role::Heading, &**name, place),
                Row::Change(at) => {
                    let change = &self.changes[*at];
                    let before = match change.before.as_str() {
                        "" => String::new(),
                        before => format!("before {before}"),
                    };
                    AccessNode::new(Role::Row, &*change.name, place)
                        .with_value(&*change.now)
                        .describing(before)
                }
            };
            node.placed(at, self.rows.len())
        });
        AccessNode::new(Role::Table, "Changed values", body).with_children(rows)
    }

    /// The name of what they belong to, and below it `name  before -> now` for each of them. Only the rows in view are drawn.
    pub fn paint(&self, ctx: &mut Paint<'_>, body: Rect) {
        let (theme, font) = (ctx.theme, Font::ui());
        ctx.canvas.fill_rect(body, theme.background);
        let first = (self.scroll / ROW) as usize;
        let shown = (body.height / ROW) as usize + 2;
        let name_wide = (body.width * 0.28).clamp(120.0, 280.0);
        let arrow_wide = 2.0 * space::APART;
        let value_wide =
            ((body.width - name_wide - space::EDGE * 3.0 - arrow_wide) * 0.5).max(80.0);
        ctx.canvas.clipped(body, |canvas| {
            for (at, row) in self.rows.iter().enumerate().skip(first).take(shown) {
                let y = body.y + at as f32 * ROW - self.scroll;
                let place = Rect::new(body.x + space::EDGE, y, body.width - 2.0 * space::EDGE, ROW);
                let change = match row {
                    Row::Of(name) => {
                        parts::word(canvas, parts::bold(), place, name, text::NAME, theme.ink());
                        continue;
                    }
                    Row::Change(at) => &self.changes[*at],
                };
                let mut x = place.x + space::EDGE;
                parts::word(
                    canvas,
                    &font,
                    Rect::new(x, y, name_wide, ROW),
                    &change.name,
                    text::NAME,
                    theme.ink(),
                );
                x += name_wide;
                let sides = [
                    (&change.before, theme.quiet()),
                    (&change.now, theme.ink_of(Tone::Warning)),
                ];
                for (nth, ((value, ink), color)) in sides.into_iter().zip(change.colors).enumerate()
                {
                    if nth == 1 {
                        let arrow = Rect::new(x, y, arrow_wide, ROW);
                        parts::sign(canvas, arrow, Icon::ARROW_RIGHT, text::SMALL, theme.quiet());
                        x += arrow_wide;
                    }
                    let mut cell = Rect::new(x, y, value_wide, ROW);
                    if let Some(color) = color {
                        let swatch = Rect::new(x, y + (ROW - SWATCH) * 0.5, SWATCH, SWATCH);
                        canvas.rounded_rect(swatch, corner::FIELD, color);
                        canvas.stroke_rect(swatch, corner::FIELD, line::THIN, theme.line());
                        cell.x = swatch.right() + space::NEAR;
                        cell.width = (value_wide - SWATCH - space::NEAR).max(0.0);
                    }
                    parts::word(canvas, &font, cell, value, text::NAME, ink);
                    x += value_wide;
                }
            }
        });
    }
}

/// The changes below the names of what they belong to, in the order in which those come up first.
fn rows(changes: &[ValueChange]) -> Vec<Row> {
    let mut owners: Vec<(&str, Vec<usize>)> = Vec::new();
    let mut known: HashMap<&str, usize> = HashMap::new();
    for (at, change) in changes.iter().enumerate() {
        let owner = *known.entry(&change.of).or_insert_with(|| {
            owners.push((&change.of, Vec::new()));
            owners.len() - 1
        });
        owners[owner].1.push(at);
    }
    let rows = owners.into_iter().flat_map(|(of, its)| {
        std::iter::once(Row::Of(of.to_owned())).chain(its.into_iter().map(Row::Change))
    });
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_changes_of_one_thing_stand_together_and_the_keys_go_through_them() {
        let change = |of: &str, name: &str| ValueChange {
            of: of.into(),
            name: name.into(),
            ..ValueChange::default()
        };
        let mut values = Values {
            on: true,
            ..Values::default()
        };
        assert!(!values.shows(), "there is nothing to show");
        values.set(vec![
            change("Lamp", "color"),
            change("Door", "width"),
            change("Lamp", "range"),
        ]);
        let read = |row: &Row| match row {
            Row::Of(name) => format!("{name}:"),
            Row::Change(at) => values.changes[*at].name.clone(),
        };
        assert_eq!(
            values.rows.iter().map(read).collect::<Vec<_>>(),
            ["Lamp:", "color", "range", "Door:", "width"]
        );
        let room = 2.0 * ROW;
        let mut goes = |key| {
            assert!(values.key(key, room));
            values.scroll / ROW
        };
        assert_eq!(
            [
                Key::Down,
                Key::PageDown,
                Key::End,
                Key::Down,
                Key::Up,
                Key::Home
            ]
            .map(&mut goes),
            [1.0, 2.0, 3.0, 3.0, 2.0, 0.0]
        );
        assert!(!values.key(Key::A, room));
    }
}
