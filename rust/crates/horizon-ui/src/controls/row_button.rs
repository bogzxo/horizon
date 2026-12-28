//! One thing over the whole width that says what holds and opens where another can be chosen, such as the branch of a repository.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Icon, Ink, State, Variant, corner, icon, parts, space, text};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// How high it is with one row.
const ONE: f32 = 28.0;
/// The same of each of two, which belong together.
const EACH: f32 = 22.0;
/// What is said behind the name is left out where there is less room than this.
const LEAST: f32 = 60.0;

/// What a [`RowButton`] shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowFace {
    pub icon: Option<Icon>,
    /// The name, or some words in the colors of what they are about.
    pub words: Vec<(String, Ink)>,
    /// What there is to say about it, behind the name or in a row of its own.
    pub says: (String, Tone),
    /// The same in fewer words for where there is less room. Without it the dots stand there.
    pub says_in_short: String,
    /// What is said stands below the name.
    pub has_two_rows: bool,
    /// It can be pressed.
    pub is_live: bool,
    pub tip: String,
}

/// A row with a name and what is said of it, that can be pressed. That is an [`Action::Pressed`].
#[derive(Clone, Debug, Default)]
pub struct RowButton {
    face: RowFace,
    is_over: bool,
    is_held: bool,
}

impl RowButton {
    pub fn new(face: RowFace) -> Self {
        Self {
            face,
            ..Self::default()
        }
    }

    pub const fn face(&self) -> &RowFace {
        &self.face
    }

    pub fn set_face(&mut self, face: RowFace) {
        self.is_held &= face.is_live;
        self.face = face;
    }

    pub const fn height(&self) -> f32 {
        if self.face.has_two_rows {
            EACH * 2.0
        } else {
            ONE
        }
    }

    /// How far its ground reaches out of its text, so that the text can stand below that of what is above it.
    pub const fn reach(&self) -> f32 {
        if self.face.has_two_rows {
            0.0
        } else {
            space::INNER
        }
    }

    fn says(&self, room: f32) -> &str {
        let face = &self.face;
        let is_cut = Font::ui().measure(&face.says.0, text::SIDE).x > room;
        if is_cut && !face.says_in_short.is_empty() {
            &face.says_in_short
        } else {
            &face.says.0
        }
    }
}

impl Widget for RowButton {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let face = &self.face;
        let role = if face.is_live {
            Role::Button
        } else {
            Role::Label
        };
        let name: String = face.words.iter().map(|(words, _)| words.as_str()).collect();
        let node = AccessNode::new(role, name.trim(), bounds);
        Some(node.with_value(&face.says.0).describing(&face.tip))
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.height())
    }

    fn focusable(&self) -> bool {
        self.face.is_live
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        (self.face.is_live && bounds.contains(point)).then_some(Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let is_said = bounds.contains(point) && !self.face.tip.is_empty();
        is_said.then(|| self.face.tip.clone())
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, area, face) = (ctx.theme, ctx.bounds, &self.face);
        let state = match (self.is_held, self.is_over && ctx.hovered) {
            (true, true) => State::Pressed,
            (true, false) => State::Rest,
            (false, is_over) => State::over(is_over),
        };
        if face.is_live
            && let Some(fill) = Variant::Ghost.colors(t, state).0
        {
            ctx.canvas
                .rounded_rect(area, t.radius(corner::BUTTON), fill);
        }
        let high = if face.has_two_rows { EACH } else { area.height };
        let reach = self.reach();
        let mut room = Rect::new(
            area.x + reach,
            area.y,
            (area.width - reach * 2.0).max(0.0),
            high,
        );
        let end = room.right();
        if face.has_two_rows {
            let below = room.translate(Vec2::new(0.0, high));
            let ink = t.ink_of(face.says.1);
            parts::word(
                ctx.canvas,
                &Font::ui(),
                below,
                &face.says.0,
                text::NAME,
                ink,
            );
        }
        if let Some(sign) = face.icon {
            let place = Rect::new(room.x, room.y, icon::USUAL, room.height);
            parts::sign(ctx.canvas, place, sign, icon::USUAL, t.quiet());
            room.x = place.right() + space::INNER;
            room.width = (end - room.x).max(0.0);
        }
        for (said, ink) in &face.words {
            let ink = t.ink_by(*ink);
            room.x = parts::word(ctx.canvas, &Font::ui(), room, said, text::NAME, ink);
            room.width = (end - room.x).max(0.0);
        }
        room.x += space::INNER;
        room.width -= space::INNER;
        if !face.has_two_rows && room.width >= LEAST {
            let ink = match face.says.1 {
                Tone::Neutral => t.quiet(),
                tone => t.ink_of(tone),
            };
            parts::word(
                ctx.canvas,
                &Font::ui(),
                room,
                self.says(room.width),
                text::SIDE,
                ink,
            );
        }
        if ctx.focus_visible() {
            parts::ring(ctx.canvas, t, area, t.radius(corner::BUTTON));
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let is_over = ctx.bounds.contains(pointer.position);
                if is_over != self.is_over {
                    self.is_over = is_over;
                    ctx.redraw();
                }
                match pointer.phase {
                    Phase::Down
                        if is_over && self.face.is_live && pointer.button == MouseButton::Left =>
                    {
                        self.is_held = true;
                        ctx.focus();
                        ctx.capture();
                    }
                    Phase::Up | Phase::Cancel if self.is_held => {
                        self.is_held = false;
                        ctx.release();
                        if pointer.phase == Phase::Up && is_over {
                            ctx.emit(Action::Pressed);
                        }
                    }
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter | Key::Space,
                down: true,
                ..
            } if ctx.focused && self.face.is_live => {
                ctx.emit(Action::Pressed);
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}
