//! The card with the value of a name in code: the value with its type, and what is in it as far as it is open. A value can be
//! written over in place, and buttons at the right of the head do more with it.

use std::cell::Cell;
use std::ops::{Deref, DerefMut};

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::controls::{TextBox, Tool};
use crate::look::parts::{self, Variant};
use crate::look::{State, corner, height, icon, line, space, text};
use crate::theme::Elevation;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

const FONT_PX: f32 = text::SIDE;
const HEAD: f32 = height::BUTTON;
const ROW: f32 = height::CHIP;
/// The side of a button in the head.
const SIDE: f32 = height::CHIP;
const INDENT: f32 = space::EDGE;
const ROWS_SHOWN: usize = 12;
const NARROWEST: f32 = 180.0;
const WIDEST: f32 = 620.0;
/// The longest value that can be typed.
const LONGEST: usize = 4096;
const WRITE: &str = "Press to set the value";

/// One value of a [`ValueTip`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TipValue {
    /// The same for the same value when the rows are given anew. What is being typed stays with it.
    pub id: u64,
    pub name: String,
    /// As it is shown.
    pub value: String,
    /// Its type, in small letters behind it.
    pub kind: String,
    /// How deep it is in the value that the card is about.
    pub depth: usize,
    /// There is something in it, so its row opens.
    pub has_more: bool,
    pub is_open: bool,
    pub has_changed: bool,
    /// It has no value yet.
    pub is_unset: bool,
    /// What stands in the field when somebody writes over it, `None` when nobody can.
    pub draft: Option<String>,
}

/// What somebody did with the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TipAsk {
    /// Opens or closes a row, by the id of its value.
    Open(u64),
    /// Another value for the one with this id.
    Write(u64, String),
    /// A button of the head, by its id.
    Button(String),
}

/// What a [`ValueTip`] shows and does.
pub trait TipModel: 'static {
    /// The place of the name in the code. The card opens below it, or above it when there is no room below.
    fn word(&self) -> Rect;

    /// The value that the card is about. There is no card without one.
    fn root(&self) -> Option<&TipValue>;

    /// What is in it as far as it is open, from top to bottom.
    fn rows(&self) -> &[TipValue];

    /// The buttons of the head, from the right to the left. They are small, so only their icons are shown.
    fn tools(&self) -> &[Tool];

    fn asked(&mut self, what: TipAsk);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// The head is line 0, the first row line 1.
    Line(usize),
    Tool(usize),
}

/// A [`TipModel`] as a clear widget over an editor, where only the card is in the way of the pointer. Whatever the model can do
/// can be done with the tip.
pub struct ValueTip<M: TipModel> {
    model: M,
    /// The value that is written over, by its id, and the field.
    typed: Option<(u64, TextBox)>,
    /// The pointer went down in the field and marks its text.
    marks: bool,
    /// The first row in sight, for the card about the value with this id. Another one begins at its top.
    first: (u64, usize),
    /// A turn of the wheel that wasn't a whole row yet.
    turned: f32,
    over: Option<Part>,
    /// The part that the keyboard went to.
    at: Option<Part>,
    /// Where it was drawn.
    card: Cell<Rect>,
}

impl<M: TipModel> Deref for ValueTip<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: TipModel> DerefMut for ValueTip<M> {
    fn deref_mut(&mut self) -> &mut M {
        &mut self.model
    }
}

fn field(value: &str) -> TextBox {
    let mut field = TextBox::new(value).bare();
    field.set_max_length(LONGEST);
    field.set_text_scale(FONT_PX / text::NAME);
    field.select(0, usize::MAX);
    field
}

/// How far behind the start of `name =` the value goes. A space at the end of a text has no width of its own.
fn value_offset(font: &Font, name: &str) -> f32 {
    let width = |text: &str| font.measure(text, FONT_PX).x;
    width(name) + width("= =") - width("==")
}

/// How wide a value is with its name.
fn wide(font: &Font, value: &TipValue) -> f32 {
    let kind = match value.kind.as_str() {
        "" => 0.0,
        kind => font.measure(kind, text::SMALL).x + if value.value.is_empty() { 0.0 } else { space::INNER },
    };
    let words = font.measure(&value.name, FONT_PX).x + font.measure(&value.value, FONT_PX).x;
    words + font.measure(" = ", FONT_PX).x + kind
}

impl<M: TipModel> ValueTip<M> {
    pub const fn of(model: M) -> Self {
        Self {
            model,
            typed: None,
            marks: false,
            first: (0, 0),
            turned: 0.0,
            over: None,
            at: None,
            card: Cell::new(Rect::ZERO),
        }
    }

    pub fn is_open(&self) -> bool {
        self.root().is_some()
    }

    /// Where the card is on the screen, once it was drawn.
    pub fn card(&self) -> Option<Rect> {
        let card = self.card.get();
        (self.is_open() && !card.is_empty()).then_some(card)
    }

    /// Whether somebody writes a value. It ends when that value isn't there any more.
    pub fn is_typing(&self) -> bool {
        self.typed_line().is_some()
    }

    pub fn stop_typing(&mut self) {
        self.typed = None;
    }

    fn line(&self, at: usize) -> Option<&TipValue> {
        match at.checked_sub(1) {
            Some(row) => self.rows().get(row),
            None => self.root(),
        }
    }

    /// Whether a press on it lets somebody write another one.
    fn can_write(&self, value: &TipValue) -> bool {
        !value.has_more && value.draft.is_some()
    }

    fn line_of(&self, id: u64) -> Option<usize> {
        let lines = self.root().into_iter().chain(self.rows());
        lines.into_iter().position(|value| value.id == id)
    }

    fn typed_line(&self) -> Option<usize> {
        self.line_of(self.typed.as_ref()?.0)
    }

    fn last_first(&self) -> usize {
        self.rows().len().saturating_sub(ROWS_SHOWN)
    }

    fn first_row(&self) -> usize {
        let is_same = self.root().is_some_and(|root| root.id == self.first.0);
        if is_same {
            self.first.1.min(self.last_first())
        } else {
            0
        }
    }

    fn scroll_to(&mut self, row: usize) {
        let id = self.root().map_or(0, |root| root.id);
        self.first = (id, row.min(self.last_first()));
    }

    fn shown(&self) -> impl Iterator<Item = (usize, &TipValue)> {
        let first = self.first_row();
        let rows = self.rows().iter().enumerate();
        rows.skip(first)
            .take(ROWS_SHOWN)
            .map(|(row, value)| (row + 1, value))
    }

    fn tool_place(card: Rect, nth: usize) -> Rect {
        let x = card.right() - space::TIGHT - SIDE * (nth + 1) as f32;
        Rect::new(x, card.y + (HEAD - SIDE) * 0.5, SIDE, SIDE)
    }

    fn place(&self, font: &Font, bounds: Rect) -> Rect {
        let Some(root) = self.root() else {
            return Rect::ZERO;
        };
        let head = wide(font, root) + SIDE * self.tools().len() as f32 + space::INNER;
        let rows = self
            .shown()
            .map(|(_, value)| wide(font, value) + INDENT * (value.depth + 1) as f32);
        let edge = space::INNER;
        let most = (bounds.width - edge * 2.0).clamp(NARROWEST, WIDEST);
        let width = rows.fold(head, f32::max) + space::GAP * 2.0;
        let width = width.clamp(NARROWEST, most).ceil();
        let high = match self.rows().len().min(ROWS_SHOWN) {
            0 => HEAD,
            rows => HEAD + rows as f32 * ROW + space::TIGHT * 2.0,
        };
        let word = self.word();
        let x = word.x.min(bounds.right() - edge - width);
        let below = word.bottom() + space::TIGHT;
        let y = if below + high <= bounds.bottom() - edge {
            below
        } else {
            (word.y - space::TIGHT - high).max(bounds.y + edge)
        };
        Rect::new(x.max(bounds.x + edge).round(), y.round(), width, high)
    }

    /// All of a line, `None` when it is out of sight.
    fn line_place(&self, card: Rect, at: usize) -> Option<Rect> {
        let Some(row) = at.checked_sub(1) else {
            return Some(Rect::new(card.x, card.y, card.width, HEAD));
        };
        let nth = row.checked_sub(self.first_row());
        let nth = nth.filter(|nth| *nth < ROWS_SHOWN)?;
        let y = card.y + HEAD + space::TIGHT + ROW * nth as f32;
        let inside = card.width - space::TIGHT * 2.0;
        Some(Rect::new(card.x + space::TIGHT, y, inside, ROW))
    }

    /// Where a line is written, behind its arrow and before the buttons.
    fn words_place(&self, card: Rect, at: usize) -> Option<Rect> {
        let place = self.line_place(card, at)?;
        let (x, right) = if at == 0 {
            let tools = SIDE * self.tools().len() as f32;
            (card.x + space::GAP, card.right() - space::GAP - tools)
        } else {
            let steps = self.line(at)?.depth + 1;
            let x = place.x + space::HAIR * 2.0 + INDENT * steps as f32;
            (x, place.right() - space::TIGHT)
        };
        Some(Rect::new(x, place.y, (right - x).max(0.0), place.height))
    }

    /// Where a new value is typed.
    fn field_place(&self, font: &Font) -> Option<Rect> {
        let (at, card) = (self.typed_line()?, self.card()?);
        let place = self.words_place(card, at)?;
        let name = format!("{} =", self.line(at)?.name);
        // The field has some room of its own before its text.
        let x = place.x + value_offset(font, &name) - space::INNER;
        Some(Rect::new(
            x,
            place.y,
            (place.right() - x).max(0.0),
            place.height,
        ))
    }

    /// Hands something to the field. True when the field took it.
    fn to_field(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(place) = self.field_place(&ctx.font) else {
            return false;
        };
        let Some((_, field)) = &mut self.typed else {
            return false;
        };
        let mut child = ctx.nested(place);
        field.event(&mut child, event);
        let actions = child.take_actions();
        let is_done = actions.iter().any(|it| matches!(it, Action::Submitted(_)));
        let is_taken = ctx.absorb(child);
        if is_done {
            self.take_typed();
        }
        ctx.redraw();
        is_taken
    }

    fn take_typed(&mut self) {
        let at = self.typed_line();
        let Some((id, field)) = self.typed.take() else {
            return;
        };
        let before = at.and_then(|at| self.line(at)?.draft.as_deref());
        if before.is_some_and(|before| before != field.text()) {
            let value = field.text().to_owned();
            self.model.asked(TipAsk::Write(id, value));
        }
    }

    fn part_at(&self, point: Vec2) -> Option<Part> {
        let card = self.card().filter(|card| card.contains(point))?;
        if point.y < card.y + HEAD {
            let mut tools = 0..self.tools().len();
            let tool = tools.find(|nth| Self::tool_place(card, *nth).contains(point));
            return Some(tool.map_or(Part::Line(0), Part::Tool));
        }
        let mut lines = self.shown().map(|(at, _)| at);
        let at = lines.find(|at| {
            let place = self.line_place(card, *at);
            place.is_some_and(|place| place.contains(point))
        });
        at.map(Part::Line)
    }

    fn press(&mut self, ctx: &mut EventCtx, part: Part) {
        let at = match part {
            Part::Line(at) => at,
            Part::Tool(nth) => {
                let tool = self.tools().get(nth).filter(|tool| !tool.is_off);
                if let Some(id) = tool.map(|tool| tool.id.clone()) {
                    self.model.asked(TipAsk::Button(id));
                }
                return;
            }
        };
        let Some(value) = self.line(at) else { return };
        let id = value.id;
        if value.has_more {
            // What the card is about is always open.
            if at > 0 {
                self.model.asked(TipAsk::Open(id));
            }
        } else if let Some(draft) = &value.draft {
            if self.typed.as_ref().is_none_or(|(typed, _)| *typed != id) {
                self.typed = Some((id, field(draft)));
            }
            ctx.focus();
        }
    }

    /// The keys of the card while nobody types in it. True when it was one.
    fn key(&mut self, ctx: &mut EventCtx, key: Key) -> bool {
        let last = self.rows().len();
        let at = match self.at {
            Some(Part::Line(at)) => Some(at.min(last)),
            _ => None,
        };
        let to = match key {
            Key::Down => at.map_or(0, |at| (at + 1).min(last)),
            Key::Up => at.map_or(0, |at| at.saturating_sub(1)),
            Key::Home => 0,
            Key::End => last,
            Key::Tab => {
                let nth = match self.at {
                    Some(Part::Tool(nth)) => nth + 1,
                    _ => 0,
                };
                let is_tool = nth < self.tools().len();
                self.at = Some(if is_tool {
                    Part::Tool(nth)
                } else {
                    Part::Line(0)
                });
                return true;
            }
            Key::Left | Key::Right => {
                let value = at.filter(|at| *at > 0).and_then(|at| self.line(at));
                let is_open = key == Key::Left;
                let turns = value.filter(|it| it.has_more && it.is_open == is_open);
                if let Some(id) = turns.map(|value| value.id) {
                    self.model.asked(TipAsk::Open(id));
                }
                return true;
            }
            Key::Enter | Key::KeypadEnter | Key::Space | Key::F2 => {
                let Some(part) = self.at else { return false };
                self.press(ctx, part);
                return true;
            }
            _ => return false,
        };
        self.at = Some(Part::Line(to));
        if let Some(row) = to.checked_sub(1) {
            let first = self.first_row();
            self.scroll_to(first.clamp((row + 1).saturating_sub(ROWS_SHOWN), row));
        }
        true
    }

    /// A name with its value and its type, or the field that changes the value.
    fn paint_words(&self, ctx: &mut Paint<'_>, card: Rect, at: usize) {
        let (Some(value), Some(mut room)) = (self.line(at), self.words_place(card, at)) else {
            return;
        };
        let (font, t) = (ctx.font, ctx.theme);
        let name = format!("{} =", value.name);
        parts::word(ctx.canvas, font, room, &name, FONT_PX, t.quiet());
        let field = self.typed.as_ref().filter(|(id, _)| *id == value.id);
        if let (Some((_, field)), Some(place)) = (field, self.field_place(font)) {
            field.paint(&mut Paint {
                canvas: &mut *ctx.canvas,
                bounds: place,
                ..*ctx
            });
            return;
        }
        let ink = if value.has_changed {
            t.held()
        } else if value.is_unset {
            t.quiet()
        } else {
            t.ink()
        };
        let by = value_offset(font, &name).min(room.width);
        (room.x, room.width) = (room.x + by, room.width - by);
        let mut end = parts::word(ctx.canvas, font, room, &value.value, FONT_PX, ink);
        if !value.value.is_empty() {
            end += space::INNER;
        }
        if !value.kind.is_empty() && end < room.right() {
            let room = Rect::new(end, room.y, room.right() - end, room.height);
            let room = parts::level(room, (font, text::SMALL), (font, FONT_PX));
            parts::word(ctx.canvas, font, room, &value.kind, text::SMALL, t.quiet());
        }
    }

    fn paint_ring(&self, ctx: &mut Paint<'_>, card: Rect) {
        let area = match self.at.filter(|_| ctx.focused && !self.is_typing()) {
            Some(Part::Line(at)) => self.line_place(card, at),
            Some(Part::Tool(nth)) => Some(Self::tool_place(card, nth)),
            None => None,
        };
        if let Some(area) = area {
            let radius = ctx.theme.radius(corner::BUTTON);
            parts::ring(ctx.canvas, ctx.theme, area, radius);
        }
    }
}

impl<M: TipModel> ValueTip<M> {
    fn line_aloud(&self, card: Rect, at: usize) -> Option<AccessNode> {
        let (value, place) = (self.line(at)?, self.line_place(card, at)?);
        let mut says = vec![value.kind.as_str()];
        if value.has_changed {
            says.push("changed");
        }
        if self.can_write(value) {
            says.push(WRITE);
        }
        says.retain(|says| !says.is_empty());
        let depth = if at == 0 { 0 } else { value.depth + 1 };
        let node = AccessNode::new(Role::TreeItem, &*value.name, place)
            .with_value(&*value.value)
            .describing(says.join(", "))
            .at_level(depth)
            .placed(at, self.rows().len() + 1)
            .selected(self.at == Some(Part::Line(at)));
        // The value itself is always open.
        let opens = value.has_more && at > 0;
        Some(node.expanded(opens.then_some(value.is_open)))
    }
}

impl<M: TipModel> Widget for ValueTip<M> {
    fn access_node(&self, _bounds: Rect) -> Option<AccessNode> {
        let (root, card) = (self.root()?, self.card()?);
        let shown = self.shown().map(|(at, _)| at);
        let lines = [0].into_iter().chain(shown);
        let mut lines: Vec<_> = lines.filter_map(|at| self.line_aloud(card, at)).collect();
        if let (Some(at), Some((_, field))) = (self.typed_line(), &self.typed)
            && let Some(place) = self.field_place(&Font::ui())
            && let Some(mut field) = field.access_node(place)
        {
            self.line(at)?.name.clone_into(&mut field.name);
            lines.push(field);
        }
        let tools = self.tools().iter().enumerate().map(|(nth, tool)| {
            let node = tool.access_node(Self::tool_place(card, nth));
            node.selected(self.at == Some(Part::Tool(nth)))
        });
        Some(
            AccessNode::new(Role::Tree, &*root.name, card)
                .with_children(lines)
                .with_children(tools),
        )
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn visual_outset(&self) -> f32 {
        Elevation::E2.outset()
    }

    /// It lies over all of the editor, but only the card is in the way of the pointer.
    fn contains_hit_point(&self, _bounds: Rect, _font: &Font, point: Vec2) -> bool {
        self.card().is_some_and(|card| card.contains(point))
    }

    fn cursor(&self, _bounds: Rect, point: Vec2) -> Option<Cursor> {
        let at = match self.part_at(point)? {
            Part::Line(at) => at,
            Part::Tool(_) => return Some(Cursor::Pointer),
        };
        let value = self.line(at)?;
        Some(if self.typed_line() == Some(at) {
            Cursor::Text
        } else if (value.has_more && at > 0) || (!value.has_more && value.draft.is_some()) {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
    }

    fn tooltip_at(&self, _bounds: Rect, point: Vec2) -> Option<String> {
        match self.part_at(point)? {
            Part::Tool(nth) => Some(self.tools().get(nth)?.tip.clone()),
            Part::Line(at) => {
                let value = self.line(at)?;
                self.can_write(value).then(|| WRITE.to_owned())
            }
        }
    }

    fn focusable(&self) -> bool {
        self.is_open()
    }

    fn wants_tab(&self) -> bool {
        self.is_open()
    }

    fn accepts_text(&self) -> bool {
        self.is_typing()
    }

    fn accepts_scroll(&self) -> bool {
        self.rows().len() > ROWS_SHOWN
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let card = self.place(ctx.font, ctx.bounds);
        self.card.set(card);
        if card.is_empty() {
            return;
        }
        let t = ctx.theme;
        let radius = t.radius(corner::FLOAT);
        parts::lifted(ctx.canvas, t, card, radius, t.popup(), Elevation::E2);
        for (nth, tool) in self.tools().iter().enumerate() {
            let state = State::over(self.over == Some(Part::Tool(nth))).unless_off(tool.is_off);
            let place = Self::tool_place(card, nth);
            let face = tool.face();
            parts::button(ctx.canvas, ctx.font, t, place, face, Variant::Ghost, state);
        }
        self.paint_words(ctx, card, 0);
        if !self.rows().is_empty() {
            parts::rule(ctx.canvas, t, card.x, card.y + HEAD, card.width);
        }
        for (at, value) in self.shown() {
            let Some(place) = self.line_place(card, at) else {
                continue;
            };
            let glow = if self.over == Some(Part::Line(at)) {
                1.0
            } else {
                0.0
            };
            parts::row(ctx.canvas, t, place, false, glow);
            if value.has_more {
                let x = place.x + space::HAIR * 2.0 + INDENT * value.depth as f32;
                let arrow = Rect::new(x, place.y, icon::ARROW, ROW);
                parts::fold(ctx.canvas, t, arrow, value.is_open);
            }
            self.paint_words(ctx, card, at);
        }
        let all = self.rows().len();
        if all > ROWS_SHOWN {
            let track = ROWS_SHOWN as f32 * ROW;
            let y = card.y + HEAD + space::TIGHT + track * self.first_row() as f32 / all as f32;
            let high = (track * ROWS_SHOWN as f32 / all as f32).max(space::STEP);
            let x = card.right() - space::TIGHT - line::THIN;
            let thumb = Rect::new(x, y, space::TIGHT, high);
            parts::scroll(ctx.canvas, t, thumb, State::Rest);
        }
        self.paint_ring(ctx, card);
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.typed.is_some() && !self.is_typing() {
            self.typed = None;
            ctx.redraw();
        }
        if let Some(place) = self.field_place(&ctx.font)
            && let Some((_, field)) = &mut self.typed
        {
            ctx.forward(place, |child| field.tick(child, dt));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.is_open() {
            return;
        }
        match &event.event {
            InputEvent::MouseMotion(_) if self.marks => {
                self.to_field(ctx, event);
            }
            InputEvent::MouseMotion(point) => {
                let over = self.part_at(*point);
                if over != self.over {
                    self.over = over;
                    ctx.redraw();
                }
                return;
            }
            InputEvent::Scroll(scroll) if self.rows().len() > ROWS_SHOWN => {
                let page = Vec2::splat(ROWS_SHOWN as f32 * ROW);
                let rows = self.turned - scroll.pixels(page).y / ROW;
                let last = self.last_first() as f32;
                let to = (self.first_row() as f32 + rows).clamp(0.0, last);
                self.turned = to.fract();
                self.scroll_to(to as usize);
                self.over = self.part_at(event.mouse);
            }
            InputEvent::Pointer(up)
                if self.marks && matches!(up.phase, Phase::Up | Phase::Cancel) =>
            {
                self.to_field(ctx, event);
                self.marks = false;
                ctx.release();
            }
            InputEvent::Pointer(press)
                if press.phase == Phase::Down && press.button == MouseButton::Left =>
            {
                let field = self.field_place(&ctx.font);
                if field.is_some_and(|field| field.contains(press.position)) {
                    self.marks = true;
                    self.to_field(ctx, event);
                    ctx.focus();
                    ctx.capture();
                } else if let Some(part) = self.part_at(press.position) {
                    self.at = None;
                    self.press(ctx, part);
                } else {
                    return;
                }
            }
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } if self.is_typing() => self.typed = None,
            _ if ctx.focused && self.is_typing() => {
                if !self.to_field(ctx, event) {
                    return;
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt => {
                if !self.key(ctx, *key) {
                    return;
                }
            }
            _ => return,
        }
        ctx.consume();
        ctx.redraw();
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Canvas;
    use horizon_input::InputState;
    use horizon_layout::{Fill, Style};

    use super::*;
    use crate::Ui;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, 600.0);

    #[derive(Default)]
    struct Known {
        root: Option<TipValue>,
        rows: Vec<TipValue>,
        tools: Vec<Tool>,
        asked: Vec<TipAsk>,
    }

    impl TipModel for Known {
        fn word(&self) -> Rect {
            Rect::new(100.0, 80.0, 40.0, 20.0)
        }

        fn root(&self) -> Option<&TipValue> {
            self.root.as_ref()
        }

        fn rows(&self) -> &[TipValue] {
            &self.rows
        }

        fn tools(&self) -> &[Tool] {
            &self.tools
        }

        fn asked(&mut self, what: TipAsk) {
            self.asked.push(what);
        }
    }

    fn number(id: u64, name: &str) -> TipValue {
        TipValue {
            id,
            name: name.to_owned(),
            value: "1".to_owned(),
            draft: Some("1".to_owned()),
            ..TipValue::default()
        }
    }

    fn holds(id: u64, name: &str) -> TipValue {
        TipValue {
            has_more: true,
            ..number(id, name)
        }
    }

    struct Shown {
        ui: Ui,
        id: crate::WidgetId,
        input: InputState,
        time: f64,
    }

    impl Shown {
        fn new(rows: Vec<TipValue>) -> Self {
            let known = Known {
                root: Some(holds(1, "me")),
                rows,
                tools: vec![Tool::new("watch", "Watch").with_tip("Watch it")],
                asked: Vec::new(),
            };
            let mut ui = Ui::new();
            let id = ui.add(ValueTip::of(known));
            let fills = Style {
                fill: Fill::Both,
                ..Style::default()
            };
            ui.set_style(id, fills);
            let mut shown = Self {
                ui,
                id,
                input: InputState::default(),
                time: 0.0,
            };
            shown.after(InputEvent::moved(Vec2::ZERO));
            shown
        }

        fn tip(&mut self) -> &mut ValueTip<Known> {
            self.ui.get_mut(self.id).expect("the card")
        }

        fn after(&mut self, event: InputEvent) -> Vec<TipAsk> {
            self.time += 1.0;
            self.input.push_at(self.time, event);
            self.ui.update(&self.input, BOUNDS, 0.02);
            self.input.end_frame();
            self.ui.draw(&mut Canvas::new(), 1.0);
            std::mem::take(&mut self.tip().asked)
        }

        fn press(&mut self, at: Vec2) -> Vec<TipAsk> {
            let mut asked = self.after(InputEvent::moved(at));
            asked.extend(self.after(InputEvent::mouse(MouseButton::Left, true, at)));
            asked.extend(self.after(InputEvent::mouse(MouseButton::Left, false, at)));
            asked
        }

        fn key(&mut self, key: Key) -> Vec<TipAsk> {
            let mut asked = self.after(InputEvent::key(key, true));
            asked.extend(self.after(InputEvent::key(key, false)));
            asked
        }

        fn middle(&mut self, at: usize) -> Vec2 {
            let tip = self.tip();
            let card = tip.card().expect("the card was drawn");
            tip.line_place(card, at).expect("in sight").center()
        }
    }

    #[test]
    fn a_new_value_goes_to_the_one_it_was_written_for() {
        let mut shown = Shown::new(vec![holds(2, "a"), number(3, "b")]);
        let at = shown.middle(2);
        assert_eq!(shown.press(at), []);
        assert!(shown.tip().is_typing());
        shown.after(InputEvent::Text("7".into()));
        // Something above it is opened meanwhile, and has a value with the same name in it.
        shown.tip().rows = vec![
            holds(2, "a"),
            number(4, "b"),
            number(5, "c"),
            number(3, "b"),
        ];
        assert_eq!(shown.key(Key::Enter), [TipAsk::Write(3, "7".to_owned())]);
        assert!(!shown.tip().is_typing());

        // After a step it can be gone.
        let at = shown.middle(4);
        shown.press(at);
        assert!(shown.tip().is_typing());
        shown.tip().rows = vec![holds(8, "a")];
        assert!(!shown.tip().is_typing());
        assert_eq!(shown.key(Key::Enter), []);
    }

    #[test]
    fn a_value_that_stays_the_same_is_not_written_and_escape_gives_up() {
        let mut shown = Shown::new(vec![number(2, "a")]);
        for (typed, key) in [(None, Key::Enter), (Some("9"), Key::Escape)] {
            let at = shown.middle(1);
            shown.press(at);
            if let Some(typed) = typed {
                shown.after(InputEvent::Text(typed.into()));
            }
            assert_eq!(shown.key(key), []);
            assert!(!shown.tip().is_typing());
        }
    }

    #[test]
    fn everything_on_the_card_is_reached_with_the_pointer_and_with_keys() {
        let rows = vec![holds(2, "a"), number(3, "b")];
        let mut shown = Shown::new(rows);
        let at = shown.middle(1);
        assert_eq!(shown.press(at), [TipAsk::Open(2)]);
        let watch = ValueTip::<Known>::tool_place(shown.tip().card().unwrap(), 0);
        let watched = TipAsk::Button("watch".to_owned());
        assert_eq!(shown.press(watch.center()), [watched.clone()]);
        let beside = shown.ui.hit_test(Vec2::new(700.0, 500.0));
        assert_eq!(beside, None, "the card takes the pointer of the code");

        let id = shown.id;
        shown.ui.set_focus(Some(id));
        shown.key(Key::Tab);
        assert_eq!(shown.key(Key::Enter), [watched]);
        shown.key(Key::Home);
        shown.key(Key::Down);
        assert_eq!(shown.key(Key::Left), [], "it is closed");
        assert_eq!(shown.key(Key::Right), [TipAsk::Open(2)]);
        shown.key(Key::Down);
        shown.key(Key::Enter);
        assert!(shown.tip().is_typing());
    }

    #[test]
    fn the_card_says_its_values_and_buttons_to_somebody_who_doesnt_see_them() {
        let mut shown = Shown::new(vec![holds(2, "a"), number(3, "b")]);
        let at = shown.middle(2);
        shown.press(at);
        let tree = shown.ui.access_tree();
        let [card] = &tree[..] else {
            panic!("{tree:?}");
        };
        assert!(card.nameless().is_empty(), "{:?}", card.nameless());
        assert_eq!((card.role, &*card.name), (Role::Tree, "me"));
        let a = card.find(Role::TreeItem, "a").expect("a value");
        assert_eq!((a.is_expanded, a.level), (Some(false), 1));
        let b = card.find(Role::TreeItem, "b").expect("a value");
        assert_eq!((&*b.value, b.is_expanded), ("1", None));
        assert!(card.find(Role::TextInput, "b").is_some(), "the field");
        assert!(card.find(Role::Button, "Watch").is_some());
    }

    #[test]
    fn the_keys_keep_their_line_in_sight_and_another_value_begins_at_its_top() {
        let rows: Vec<_> = (0..40).map(|row| number(row + 2, "it")).collect();
        let mut shown = Shown::new(rows);
        let id = shown.id;
        shown.ui.set_focus(Some(id));
        shown.key(Key::End);
        assert_eq!(shown.tip().first_row(), 40 - ROWS_SHOWN);
        for _ in 0..ROWS_SHOWN {
            shown.key(Key::Up);
        }
        assert_eq!(shown.tip().first_row(), 40 - ROWS_SHOWN - 1);
        shown.tip().root = Some(holds(100, "you"));
        assert_eq!(shown.tip().first_row(), 0);
    }
}
