//! A picker for art, such as the sprites of a skin: a field to search in over a grid of thumbnails.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::controls::TextBox;
use crate::lists::{Card, CardGrid};
use crate::look::{card, height, parts, space, text};
use crate::{Action, Cursor, EventCtx, Paint, Theme, Widget};

/// How many cards are beside each other where there is room for all of it, and how high the grid is then.
const COLUMNS: f32 = 5.0;
const HIGH: f32 = 420.0;
const FIELD: [f32; 2] = [140.0, 280.0];
const LONGEST_FILTER: usize = 40;

/// Somebody picks one of many pieces of art. A press or Enter says [`Action::Selected`] with its number and
/// [`Action::Submitted`] with its name. The arrow keys go through the grid while the keyboard stays in the field, so a name can
/// be typed at any time, and what they come by is chosen already and said with [`Action::Changed`]. Escape empties the field
/// first, then it brings back what was chosen before and says `Action::Custom("cancelled")`, as a press beside the picker does.
#[derive(Clone, Debug)]
pub struct ArtPicker {
    field: TextBox,
    grid: CardGrid,
    original: Option<usize>,
    pub enabled: bool,
    pointer: Option<Vec2>,
}

impl Default for ArtPicker {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl ArtPicker {
    pub fn new(cards: Vec<Card>) -> Self {
        let mut field = TextBox::search("Part of a name");
        field.set_max_length(LONGEST_FILTER);
        let grid = CardGrid::new("Nothing has that name").with_cards(cards);
        Self {
            field,
            grid,
            original: None,
            enabled: true,
            pointer: None,
        }
    }

    #[must_use]
    pub fn with_current(mut self, name: impl AsRef<str>) -> Self {
        self.pick_by_name(name.as_ref());
        self
    }

    pub fn cards(&self) -> &[Card] {
        self.grid.cards()
    }

    pub fn set_cards(&mut self, cards: Vec<Card>) {
        let current = self.current().map(str::to_owned);
        self.grid.set_cards(cards);
        self.grid.choose(None);
        if let Some(name) = current {
            self.pick_by_name(&name);
        }
    }

    pub fn filter(&self) -> &str {
        self.field.text()
    }

    pub fn set_filter(&mut self, filter: impl Into<String>) {
        self.field.set_text(filter);
        self.grid.set_filter(self.field.text());
    }

    /// The card that is chosen now, if any.
    pub fn chosen(&self) -> Option<&Card> {
        self.cards().get(self.grid.chosen()?)
    }

    pub fn current(&self) -> Option<&str> {
        self.chosen().map(|card| card.name.as_str())
    }

    /// The numbers of the cards that the filter lets through.
    pub fn shown(&self) -> &[usize] {
        self.grid.shown()
    }

    pub fn count_text(&self) -> String {
        match (self.shown().len(), self.cards().len()) {
            (1, 1) => "1 image".to_owned(),
            (shown, all) if shown == all => format!("{all} images"),
            (shown, all) => format!("{shown} of {all}"),
        }
    }

    pub fn pick_by_name(&mut self, name: &str) -> Option<usize> {
        let at = self.cards().iter().position(|card| card.name == name)?;
        self.grid.choose(Some(at));
        self.original = Some(at);
        Some(at)
    }

    /// Brings back what was chosen before somebody went through the grid. Answers whether that was another one.
    pub fn revert(&mut self) -> bool {
        let was = self.grid.chosen();
        self.grid.choose(self.original);
        was != self.grid.chosen()
    }

    fn cancel(&mut self, ctx: &mut EventCtx) {
        if self.revert() {
            ctx.emit(Action::Changed);
        }
        ctx.emit(Action::Custom("cancelled".into()));
        ctx.redraw();
    }

    fn commit(&mut self, ctx: &mut EventCtx) {
        self.original = self.grid.chosen();
        if let Some((at, name)) = self.original.zip(self.current().map(str::to_owned)) {
            ctx.emit(Action::Selected(at));
            ctx.emit(Action::Submitted(name));
        }
    }

    /// The field and the grid below it.
    fn places(bounds: Rect) -> [Rect; 2] {
        let inside = bounds.inset(horizon_core::Insets::all(space::EDGE));
        let wide = (inside.width * 0.5)
            .clamp(FIELD[0], FIELD[1])
            .min(inside.width);
        let field = Rect::new(inside.x, inside.y, wide, height::BUTTON);
        let top = field.bottom() + space::EDGE;
        [
            field,
            Rect::new(
                inside.x,
                top,
                inside.width,
                (inside.bottom() - top).max(0.0),
            ),
        ]
    }

    /// Hands an event to the grid. Answers whether another card is chosen by it.
    fn ask_grid(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let mut child = ctx.nested(Self::places(ctx.bounds)[1]);
        self.grid.event(&mut child, event);
        let said = child.take_actions();
        ctx.absorb(child);
        said.iter()
            .any(|action| matches!(action, Action::Selected(_)))
    }

    fn ask_field(&mut self, ctx: &mut EventCtx, event: &Event) {
        let mut child = ctx.nested(Self::places(ctx.bounds)[0]);
        self.field.event(&mut child, event);
        if child.take_actions().contains(&Action::Changed) {
            self.grid.set_filter(self.field.text());
            ctx.emit(Action::Changed);
        }
        ctx.absorb(child);
    }
}

impl Widget for ArtPicker {
    fn theme_changed(&mut self, theme: &Theme) {
        self.field.theme_changed(theme);
        self.grid.theme_changed(theme);
    }

    fn measure(&self, _font: &Font, _available: Vec2) -> Vec2 {
        let wide = COLUMNS * (card::WIDTH + space::GAP) - space::GAP;
        Vec2::new(wide, HIGH + height::BUTTON + space::EDGE) + Vec2::splat(space::EDGE * 2.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if ctx.bounds.is_empty() {
            return;
        }
        let enabled = self.enabled && ctx.enabled;
        let [field, list] = Self::places(ctx.bounds);
        parts::popup(ctx.canvas, ctx.theme, ctx.bounds);
        let is_over =
            |place: Rect| ctx.hovered && self.pointer.is_some_and(|point| place.contains(point));
        let (over_field, over_list) = (is_over(field), is_over(list));
        self.field.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            bounds: field,
            hovered: over_field,
            enabled,
            ..*ctx
        });
        self.grid.paint(&mut Paint {
            canvas: &mut *ctx.canvas,
            bounds: list,
            hovered: over_list,
            enabled,
            ..*ctx
        });
        let x = field.right() + space::EDGE;
        let count = Rect::new(x, field.y, (list.right() - x).max(0.0), field.height);
        parts::word(
            ctx.canvas,
            ctx.font,
            count,
            &self.count_text(),
            text::SIDE,
            ctx.theme.quiet(),
        );
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !self.enabled || !ctx.enabled {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                self.pointer = Some(pointer.position);
                let [field, _] = Self::places(ctx.bounds);
                match pointer.phase {
                    Phase::Down if !ctx.bounds.contains(pointer.position) => {
                        if pointer.button == MouseButton::Left {
                            self.cancel(ctx);
                        }
                    }
                    Phase::Down if field.contains(pointer.position) => self.ask_field(ctx, event),
                    Phase::Down => _ = self.ask_grid(ctx, event),
                    // A press that began in one of them goes on wherever the pointer is.
                    _ => {
                        self.ask_field(ctx, event);
                        if self.ask_grid(ctx, event) {
                            self.commit(ctx);
                        }
                    }
                }
            }
            InputEvent::Scroll(_) => _ = self.ask_grid(ctx, event),
            InputEvent::Key {
                key, down: true, ..
            } => match key {
                Key::Escape if self.field.text().is_empty() => {
                    self.cancel(ctx);
                    ctx.consume();
                }
                Key::Enter | Key::KeypadEnter => {
                    let is_shown = |at: &usize| self.shown().contains(at);
                    let at = self
                        .grid
                        .chosen()
                        .filter(is_shown)
                        .or(self.shown().first().copied());
                    if at.is_some() {
                        self.grid.choose(at);
                        self.commit(ctx);
                    }
                    ctx.consume();
                }
                Key::Left | Key::Right | Key::Home | Key::End if !self.field.text().is_empty() => {
                    self.ask_field(ctx, event)
                }
                Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End => {
                    if self.ask_grid(ctx, event) {
                        ctx.emit(Action::Changed);
                    }
                }
                _ => self.ask_field(ctx, event),
            },
            _ => self.ask_field(ctx, event),
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let [field, list] = Self::places(ctx.bounds);
        ctx.forward(field, |child| self.field.tick(child, dt));
        ctx.forward(list, |child| self.grid.tick(child, dt));
    }

    fn focusable(&self) -> bool {
        self.enabled
    }

    fn accepts_text(&self) -> bool {
        self.enabled
    }

    fn accepts_scroll(&self) -> bool {
        self.enabled
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let [field, list] = Self::places(bounds);
        if !self.enabled {
            None
        } else if field.contains(point) {
            self.field.cursor(field, point)
        } else {
            self.grid.cursor(list, point)
        }
    }
}
