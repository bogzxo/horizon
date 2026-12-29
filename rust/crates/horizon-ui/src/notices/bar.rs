//! A line over what it is about, such as a file whose compiler is missing: a sentence, what can be done, and a cross.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::{Pressed, Touched};
use crate::look::parts::{self, Face};
use crate::look::{Icon, Variant, height, icon, line, space, text};
use crate::theme::Tone;
use crate::{Appearance, Cursor, EventCtx, Paint, Widget};

/// How often a second the light at its foot crosses it while something is under way.
const BEAT: f32 = 0.6;

/// Something that can be done, with what it says under the pointer.
#[derive(Clone, Debug, PartialEq)]
struct Choice {
    says: String,
    hint: String,
    weight: Variant,
}

/// One sentence with its buttons over the whole width of a panel or a text. A press says a [`Pressed`], as that of a
/// [`NoticeCard`](super::NoticeCard) does.
#[derive(Clone, Debug, Default)]
pub struct NoticeBar {
    says: String,
    sign: Option<Icon>,
    tone: Tone,
    choices: Vec<Choice>,
    /// Something is under way whose end nobody knows.
    is_busy: bool,
    beat: f32,
    touched: Touched,
    /// The choice that the keyboard is at.
    at: usize,
}

impl NoticeBar {
    pub const HEIGHT: f32 = height::STRIP;

    pub fn new(says: impl Into<String>) -> Self {
        Self {
            says: says.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_sign(mut self, sign: Icon, tone: Tone) -> Self {
        (self.sign, self.tone) = (Some(sign), tone);
        self
    }

    /// Adds a button. `hint` is its tooltip, and can be empty.
    #[must_use]
    pub fn with_choice(
        mut self,
        says: impl Into<String>,
        hint: impl Into<String>,
        weight: Variant,
    ) -> Self {
        self.choices.push(Choice {
            says: says.into(),
            hint: hint.into(),
            weight,
        });
        self
    }

    /// Shows at its foot that something is under way.
    #[must_use]
    pub fn that_waits(mut self, waits: bool) -> Self {
        self.is_busy = waits;
        self
    }

    /// Says something else in the same place. What the pointer and the keyboard are at stays.
    pub fn say(&mut self, other: Self) {
        let (beat, touched, at) = (self.beat, self.touched, self.at);
        *self = other;
        (self.beat, self.touched) = (beat, touched);
        self.at = at.min(self.choices.len().saturating_sub(1));
    }

    pub fn says(&self) -> &str {
        &self.says
    }

    /// What the buttons say, in their order.
    pub fn choices(&self) -> impl Iterator<Item = &str> {
        self.choices.iter().map(|choice| &*choice.says)
    }

    /// The buttons and the cross, with the first button at the left.
    fn places(&self, font: &Font, bounds: Rect) -> (Vec<Rect>, Rect) {
        let high = height::CHIP + space::TIGHT;
        let y = (bounds.center().y - high * 0.5).round();
        let cross = Rect::new(bounds.right() - space::INNER - high, y, high, high);
        let mut right = cross.x - space::TIGHT;
        let mut places: Vec<_> = (self.choices.iter().rev())
            .map(|choice| {
                let wide = parts::button_width(font, Face::text(&choice.says), choice.weight);
                right -= wide + space::NEAR;
                Rect::new(right, y, wide, high)
            })
            .collect();
        places.reverse();
        (places, cross)
    }

    fn hit(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Pressed> {
        let (places, cross) = self.places(font, bounds);
        if cross.contains(point) {
            return Some(Pressed::Closed);
        }
        let at = places.iter().position(|place| place.contains(point));
        at.map(Pressed::Choice)
    }
}

impl Widget for NoticeBar {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, Self::HEIGHT)
    }

    fn focusable(&self) -> bool {
        !self.choices.is_empty()
    }

    fn leaves_focus(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        self.hit(&Font::ui(), bounds, point)
            .map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        match self.hit(&Font::ui(), bounds, point)? {
            Pressed::Closed => Some("Close".to_owned()),
            Pressed::Choice(at) => {
                Some(self.choices[at].hint.clone()).filter(|hint| !hint.is_empty())
            }
        }
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.is_busy && Appearance::motion_speed() > 0.0 {
            self.beat = (self.beat + dt * BEAT).fract();
            ctx.request_smooth();
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (font, t, bounds) = (ctx.font, ctx.theme, ctx.bounds);
        ctx.canvas.fill_rect(bounds, t.panel());
        parts::rule(
            ctx.canvas,
            t,
            bounds.x,
            bounds.bottom() - line::THIN,
            bounds.width,
        );
        let mut x = bounds.x + space::EDGE;
        if let Some(sign) = self.sign {
            let place = Rect::new(x, bounds.y, icon::USUAL, bounds.height);
            parts::sign(ctx.canvas, place, sign, icon::USUAL, t.ink_of(self.tone));
            x += icon::USUAL + space::INNER;
        }
        let (places, cross) = self.places(font, bounds);
        let until = places.first().map_or(cross.x, |place| place.x) - space::INNER;
        let room = Rect::new(x, bounds.y, (until - x).max(0.0), bounds.height);
        parts::word(ctx.canvas, font, room, &self.says, text::SIDE, t.ink());
        for (at, (choice, place)) in self.choices.iter().zip(places).enumerate() {
            let state = self.touched.state(Pressed::Choice(at));
            let face = Face::text(&choice.says);
            parts::button(ctx.canvas, font, t, place, face, choice.weight, state);
            if at == self.at && ctx.focus_visible() {
                parts::ring(ctx.canvas, t, place, t.radius(crate::look::corner::BUTTON));
            }
        }
        let state = self.touched.state(Pressed::Closed);
        let face = Face::icon(Icon::CLOSE);
        parts::button(ctx.canvas, font, t, cross, face, Variant::Ghost, state);
        if self.is_busy {
            let track = Rect::new(
                bounds.x,
                bounds.bottom() - line::MARK,
                bounds.width,
                line::MARK,
            );
            parts::progress(ctx.canvas, t, track, None, self.beat);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::MouseMotion(point) => {
                let over = self.hit(&ctx.font, ctx.bounds, *point);
                if over != self.touched.over {
                    self.touched.over = over;
                    ctx.redraw();
                }
            }
            InputEvent::Pointer(pointer) if pointer.button == MouseButton::Left => {
                let over = self.hit(&ctx.font, ctx.bounds, pointer.position);
                match pointer.phase {
                    Phase::Down if over.is_some() => {
                        self.touched.down = over;
                        ctx.capture();
                    }
                    Phase::Up if self.touched.down.is_some() => {
                        let down = self.touched.down.take();
                        ctx.release();
                        if let Some(pressed) = over.filter(|_| over == down) {
                            ctx.emit(pressed.action());
                        }
                    }
                    Phase::Cancel => self.touched.down = None,
                    _ => return,
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                match key {
                    Key::Left => self.at = self.at.saturating_sub(1),
                    Key::Right => self.at = (self.at + 1).min(self.choices.len().max(1) - 1),
                    Key::Enter | Key::KeypadEnter | Key::Space => {
                        ctx.emit(Pressed::Choice(self.at).action());
                    }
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
    use horizon_input::{InputState, Pointer};

    use super::*;
    use crate::Ui;

    const BOUNDS: Rect = Rect::new(0.0, 0.0, 800.0, NoticeBar::HEIGHT);

    #[test]
    fn its_buttons_take_the_pointer_and_the_keys() {
        let bar = NoticeBar::new("No Rust found")
            .with_choice("Install Rust", "Runs winget", Variant::Secondary)
            .with_choice("Run", "", Variant::Go);
        let (places, cross) = bar.places(&Font::ui(), BOUNDS);
        assert!(places[0].right() < places[1].x && places[1].right() < cross.x);
        assert_eq!(
            bar.tooltip_at(BOUNDS, places[0].center()).as_deref(),
            Some("Runs winget")
        );
        let mut ui = Ui::new();
        let id = ui.add(bar);
        let mut input = InputState::default();
        let mut said = |ui: &mut Ui, events: Vec<InputEvent>| -> Vec<_> {
            for event in events {
                input.push(event);
                ui.update(&input, BOUNDS, 0.016);
                input.end_frame();
            }
            let actions = ui.drain_actions();
            actions
                .filter_map(|(_, action)| Pressed::of(&action))
                .collect()
        };
        said(&mut ui, vec![InputEvent::moved(Vec2::ZERO)]);
        for (at, wanted) in [
            (places[0], Pressed::Choice(0)),
            (places[1], Pressed::Choice(1)),
            (cross, Pressed::Closed),
        ] {
            let press =
                |phase| InputEvent::Pointer(Pointer::mouse(phase, at.center(), MouseButton::Left));
            assert_eq!(
                said(&mut ui, vec![press(Phase::Down), press(Phase::Up)]),
                [wanted]
            );
        }
        ui.set_focus(Some(id));
        let keys = [Key::Right, Key::Right, Key::Enter];
        assert_eq!(
            said(&mut ui, keys.map(|key| InputEvent::key(key, true)).to_vec()),
            [Pressed::Choice(1)]
        );
    }
}
