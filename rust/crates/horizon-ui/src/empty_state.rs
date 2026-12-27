//! What a panel says that has nothing to show.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font, TextAlign, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::look::{Face, Icon, State, Variant, height, icon, parts, space, text, width};
use crate::theme::Theme;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// An icon, a title, what can be done about it, and a button that does it. They stand in the middle of the area.
///
/// As a widget it reports [`Action::Pressed`]. A widget that draws itself shows it in a part of its own area with
/// [`paint_at`](Self::paint_at) and asks [`action_rect`](Self::action_rect) where the button is.
#[derive(Clone, Debug, Default)]
pub struct EmptyState {
    pub icon: String,
    pub title: String,
    pub description: String,
    pub action_label: Option<String>,
    over: bool,
    down: bool,
}

/// Where its parts are.
struct Places {
    icon: Option<Rect>,
    title: Rect,
    words: Option<(Arc<TextLayout>, Vec2)>,
    button: Option<Rect>,
    height: f32,
}

impl EmptyState {
    #[must_use]
    pub fn new(
        icon: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        Self {
            icon: icon.into(),
            title: title.into(),
            description: description.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into()).filter(|label| !label.is_empty());
        self
    }

    fn face(&self) -> Option<Face<'_>> {
        self.action_label.as_deref().map(Face::text)
    }

    fn places(&self, font: &Font, area: Rect) -> Places {
        let wide = (area.width - space::EDGE * 2.0).clamp(0.0, width::WORDS);
        let options = TextOptions {
            max_width: Some(wide.max(1.0)),
            wrap: TextWrap::Word,
            align: TextAlign::Center,
            ..TextOptions::default()
        };
        let words = (!self.description.is_empty())
            .then(|| font.layout_shared(&self.description, text::SIDE, &options));
        let has_icon = Icon::named(&self.icon).is_some();
        let title = font.line_height(text::NAME);
        let all = if has_icon {
            icon::RAIL + space::GAP
        } else {
            0.0
        } + title
            + words
                .as_ref()
                .map_or(0.0, |words| space::TIGHT + words.size.y)
            + if self.action_label.is_some() {
                space::EDGE + height::BUTTON
            } else {
                0.0
            };
        let middle = area.center().x;
        let mut y = area.y + ((area.height - all) * 0.5).max(space::INNER).round();
        let icon =
            has_icon.then(|| Rect::new(middle - icon::RAIL * 0.5, y, icon::RAIL, icon::RAIL));
        y = icon.map_or(y, |icon| icon.bottom() + space::GAP);
        let title = Rect::new(area.x, y, area.width, title);
        y = title.bottom();
        let words = words.map(|words| {
            y += space::TIGHT;
            let at = Vec2::new((middle - words.size.x * 0.5).round(), y);
            y += words.size.y;
            (words, at)
        });
        let button = self.face().map(|face| {
            let wide = parts::button_width(font, face, Variant::Primary);
            Rect::new(
                (middle - wide * 0.5).round(),
                (y + space::EDGE).round(),
                wide,
                height::BUTTON,
            )
        });
        Places {
            icon,
            title,
            words,
            button,
            height: all,
        }
    }

    /// Where the button is when it is shown in `area`.
    #[must_use]
    pub fn action_rect(&self, font: &Font, area: Rect) -> Option<Rect> {
        self.places(font, area).button
    }

    /// Shows it in `area`. `state` is that of its button.
    pub fn paint_at(&self, canvas: &mut Canvas, font: &Font, t: &Theme, area: Rect, state: State) {
        let places = self.places(font, area);
        if let (Some(place), Some(icon)) = (places.icon, Icon::named(&self.icon)) {
            parts::sign(canvas, place, icon, icon::RAIL, t.quiet());
        }
        parts::word_in_middle(
            canvas,
            parts::bold(),
            places.title,
            &self.title,
            text::NAME,
            t.ink(),
        );
        if let Some((words, at)) = places.words {
            let scale = canvas.pixel_scale();
            canvas.draw_text(font, &words, at, text::SIDE, scale, t.quiet());
        }
        if let (Some(place), Some(face)) = (places.button, self.face()) {
            parts::button(canvas, font, t, place, face, Variant::Primary, state);
        }
    }
}

impl Widget for EmptyState {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.over.then_some(Cursor::Pointer)
    }

    fn focusable(&self) -> bool {
        self.action_label.is_some()
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let wide = if available.x.is_finite() && available.x > 0.0 {
            available.x
        } else {
            width::WORDS
        };
        let high = self.places(font, Rect::new(0.0, 0.0, wide, 0.0)).height;
        Vec2::new(wide, high + space::APART * 2.0)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let state = if self.down && self.over {
            State::Pressed
        } else {
            State::over(self.over && ctx.hovered)
        };
        self.paint_at(
            ctx.canvas,
            ctx.font,
            ctx.theme,
            ctx.bounds,
            state.unless_off(!ctx.enabled),
        );
        if ctx.focus_visible()
            && let Some(place) = self.action_rect(ctx.font, ctx.bounds)
        {
            parts::ring(ctx.canvas, ctx.theme, place, crate::look::corner::BUTTON);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.action_label.is_none() {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = self
                    .action_rect(&ctx.font, ctx.bounds)
                    .is_some_and(|place| place.contains(pointer.position));
                match pointer.phase {
                    Phase::Move if over != self.over => {
                        self.over = over;
                        ctx.redraw();
                    }
                    Phase::Down if pointer.button == MouseButton::Left && over => {
                        self.over = true;
                        self.down = true;
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up if self.down => {
                        self.down = false;
                        ctx.release();
                        if over {
                            ctx.emit(Action::Pressed);
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Cancel => self.down = false,
                    _ => {}
                }
            }
            InputEvent::Key {
                key: Key::Enter | Key::KeypadEnter | Key::Space,
                down: true,
                ..
            } if ctx.focused => {
                ctx.emit(Action::Pressed);
                ctx.consume();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_parts_stand_below_each_other_in_the_middle() {
        let font = Font::ui();
        let state = EmptyState::new(
            "inspect",
            "Nothing selected",
            "Select an entity in the view or in the tree of the scene.",
        )
        .with_action("Add One");
        let area = Rect::new(40.0, 20.0, 240.0, 400.0);
        let places = state.places(&font, area);
        let (icon, button) = (
            places.icon.expect("the icon"),
            places.button.expect("the button"),
        );
        let (words, at) = places.words.expect("the sentence");
        assert!(
            words.size.y > font.line_height(text::SIDE) * 1.5,
            "a narrow panel breaks the sentence"
        );
        assert!(
            icon.bottom() < places.title.y
                && places.title.bottom() < at.y
                && at.y + words.size.y < button.y
        );
        assert!((button.center().x - area.center().x).abs() <= 1.0);
        let above = icon.y - area.y;
        let below = area.bottom() - button.bottom();
        assert!(
            (above - below).abs() <= 2.0,
            "as much room above as below, {above} and {below}"
        );
    }
}
