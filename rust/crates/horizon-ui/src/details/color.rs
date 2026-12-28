//! The card with the colors that the row of a color opens. It floats beside the row, so what has the color can be seen while it changes.
use std::cell::Cell;

use glam::Vec2;
use horizon_core::{Color, Rect};
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Phase};

use super::Holds;
use crate::accessibility::AccessNode;
use crate::dialogs::ColorPicker;
use crate::look::{parts, space};
use crate::{Action, Cursor, EventCtx, FloatingCard, Paint, Widget};

const AROUND: f32 = space::GAP + space::HAIR;

pub(super) struct Picking {
    pub row: String,
    /// The control of the row.
    about: Rect,
    picker: ColorPicker,
    /// Where it was seen last.
    seen: Cell<Rect>,
}

/// What came of an event.
#[derive(Default)]
pub(super) struct Picked {
    pub color: Option<Color>,
    pub is_done: bool,
}

impl Picking {
    /// Opens it for what a row holds, `None` if that is no color.
    pub fn open(row: String, holds: &Holds, about: Rect) -> Option<Self> {
        let Holds::Color { color, has_opacity, offers, title, .. } = holds else { return None };
        let mut picker = ColorPicker::new(*color).with_original(Some(*color)).with_alpha(*has_opacity);
        picker = picker.with_swatches(title.as_str(), offers.clone());
        picker.starts_over = true;
        Some(Self { row, about, picker, seen: Cell::new(Rect::ZERO) })
    }

    pub fn card(&self, viewport: Rect) -> Rect {
        let size = self.picker.measure(&Font::ui(), Vec2::INFINITY) + Vec2::splat(AROUND * 2.0);
        let card = FloatingCard::beside(self.about, size, viewport.expand(-space::INNER));
        self.seen.set(card);
        card
    }

    fn inside(&self) -> Rect {
        self.seen.get().expand(-AROUND)
    }

    /// All events are its own while it is open. A press beside it keeps the color.
    pub fn event(&mut self, ctx: &mut EventCtx, event: &Event) -> Picked {
        let card = self.card(ctx.viewport);
        ctx.consume();
        if matches!(&event.event, InputEvent::Pointer(pointer) if pointer.phase == Phase::Down && !card.contains(pointer.position)) {
            return Picked { color: None, is_done: true };
        }
        let mut child = ctx.nested(self.inside());
        (child.focused, child.hovered, child.font) = (true, card.contains(event.mouse), Font::ui());
        self.picker.event(&mut child, event);
        let actions = child.take_actions();
        ctx.absorb(child);
        let mut picked = Picked::default();
        for action in actions {
            match action {
                Action::Changed => picked.color = Some(self.picker.color()),
                Action::Submitted(_) => picked.is_done = true,
                Action::Custom(name) if name == ColorPicker::CANCELLED => picked = Picked { color: self.picker.original, is_done: true },
                _ => {}
            }
        }
        picked
    }

    pub fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        let mut child = ctx.nested(self.inside());
        (child.focused, child.font) = (true, Font::ui());
        self.picker.tick(&mut child, dt);
        ctx.absorb(child);
    }

    pub fn paint(&self, ctx: &mut Paint<'_>) {
        parts::plate(ctx.canvas, ctx.theme, self.card(ctx.viewport));
        let font = Font::ui();
        self.picker.paint(&mut Paint { canvas: &mut *ctx.canvas, font: &font, bounds: self.inside(), hovered: true, focused: true, ..*ctx });
    }

    pub fn accepts_text(&self) -> bool {
        self.picker.accepts_text()
    }

    pub fn cursor(&self, point: Vec2) -> Option<Cursor> {
        self.picker.cursor(self.inside(), point)
    }

    pub fn tooltip_at(&self, point: Vec2) -> Option<String> {
        self.picker.tooltip_at(self.inside(), point)
    }

    pub fn access_node(&self) -> Option<AccessNode> {
        self.picker.access_node(self.inside())
    }
}
