//! The head of a part of a page that opens and closes.
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use glam::Vec2;

use crate::accessibility::{AccessNode, Role};
use crate::look::{State, Variant, corner, parts, space};
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// It says [`Action::Pressed`] when somebody opens or closes the part.
#[derive(Default)]
pub(super) struct Fold {
    title: String,
    /// What holds, so that it can be read while the part is closed.
    note: String,
    is_open: bool,
    is_over: bool,
    is_held: bool,
}

impl Fold {
    pub fn show(&mut self, title: &str, note: &str, is_open: bool) {
        title.clone_into(&mut self.title);
        note.clone_into(&mut self.note);
        self.is_open = is_open;
    }
}

impl Widget for Fold {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        Some(AccessNode::new(Role::Button, &*self.title, bounds).describing(&*self.note).expanded(Some(self.is_open)))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        Some(Cursor::Pointer)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, area) = (ctx.theme, ctx.bounds);
        let ground = Rect::new(area.x - space::NEAR, area.y + space::HAIR, area.width + space::NEAR * 2.0, area.height - space::TIGHT);
        let state = if self.is_held { State::Pressed } else { State::over(self.is_over && ctx.hovered) };
        if let Some(fill) = Variant::Ghost.colors(t, state).0 {
            ctx.canvas.rounded_rect(ground, t.radius(corner::BUTTON), fill);
        }
        parts::part(ctx.canvas, ctx.font, t, area, &self.title, &self.note, self.is_open);
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, t, ground, t.radius(corner::BUTTON));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => {
                let is_over = ctx.bounds.contains(*point);
                if std::mem::replace(&mut self.is_over, is_over) != is_over {
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(pointer) => {
                self.is_over = ctx.bounds.contains(pointer.position);
                match pointer.phase {
                    Phase::Down if self.is_over && pointer.button == MouseButton::Left => self.is_held = true,
                    Phase::Up | Phase::Cancel if self.is_held => {
                        self.is_held = false;
                        if self.is_over && pointer.phase == Phase::Up {
                            ctx.emit(Action::Pressed);
                        }
                    }
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && !event.modifiers.primary() && !event.modifiers.alt => {
                let turns = match key {
                    Key::Enter | Key::KeypadEnter | Key::Space => true,
                    Key::Right => !self.is_open,
                    Key::Left => self.is_open,
                    _ => false,
                };
                if turns {
                    ctx.emit(Action::Pressed);
                    ctx.consume();
                }
            }
            _ => {}
        }
    }
}
