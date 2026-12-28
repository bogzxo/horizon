//! What a panel says that has nothing to show.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font, TextAlign, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Face, Icon, State, Variant, corner, height, icon, parts, space, text, width};
use crate::theme::Theme;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// An icon, a title, what can be done about it, and buttons that do it. They stand in the middle of the area.
///
/// As a widget it reports [`Action::Selected`] with the number of the button. A widget that draws itself shows it in a part of its
/// own area with [`paint_at`](Self::paint_at) and asks [`button_places`](Self::button_places) where the buttons are.
#[derive(Clone, Debug, Default)]
pub struct EmptyState {
    pub icon: String,
    pub title: String,
    pub description: String,
    pub buttons: Vec<String>,
    over: Option<usize>,
    down: Option<usize>,
    /// The button that has the keyboard.
    at: usize,
}

/// Where its parts are.
struct Places {
    icon: Option<Rect>,
    title: Rect,
    words: Option<(Arc<TextLayout>, Vec2)>,
    buttons: Vec<Rect>,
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

    /// One more button, behind those that it has.
    #[must_use]
    pub fn with_button(mut self, label: impl Into<String>) -> Self {
        self.buttons.push(label.into());
        self
    }

    /// Where the buttons are from `top` down, and where they end. They stand beside each other where there is room, and one that is
    /// wider than the area is as wide as that.
    fn button_rows(&self, font: &Font, middle: f32, top: f32, wide: f32) -> (Vec<Rect>, f32) {
        let width_of = |label: &String| {
            parts::button_width(font, Face::text(label), Variant::Secondary).min(wide)
        };
        let mut rows: Vec<Vec<f32>> = Vec::new();
        for width in self.buttons.iter().map(width_of) {
            let row = rows
                .last_mut()
                .filter(|row| row.iter().map(|w| w + space::NEAR).sum::<f32>() + width <= wide);
            match row {
                Some(row) => row.push(width),
                None => rows.push(vec![width]),
            }
        }
        let mut places = Vec::with_capacity(self.buttons.len());
        let mut y = top;
        for row in rows {
            let all = row.iter().map(|w| w + space::NEAR).sum::<f32>() - space::NEAR;
            let mut x = (middle - all * 0.5).round();
            for width in row {
                places.push(Rect::new(x, y, width, height::BUTTON));
                x += width + space::NEAR;
            }
            y += height::BUTTON + space::NEAR;
        }
        (places, (y - space::NEAR).max(top))
    }

    fn places(&self, font: &Font, area: Rect) -> Places {
        let wide = (area.width - space::EDGE * 2.0).clamp(1.0, width::WORDS);
        let options = TextOptions {
            max_width: Some(wide),
            wrap: TextWrap::Word,
            align: TextAlign::Center,
            ..TextOptions::default()
        };
        let words = (!self.description.is_empty())
            .then(|| font.layout_shared(&self.description, text::SIDE, &options));
        let middle = area.center().x;
        let title = font.line_height(text::NAME);
        let rest = title
            + words
                .as_ref()
                .map_or(0.0, |words| space::TIGHT + words.size.y)
            + if self.buttons.is_empty() {
                0.0
            } else {
                space::EDGE + self.button_rows(font, middle, 0.0, wide).1
            };
        // Where there is no room for all of it the icon goes first.
        let icon_high = icon::RAIL + space::GAP;
        let has_icon = Icon::named(&self.icon).is_some()
            && (area.height <= 0.0 || rest + icon_high + space::INNER * 2.0 <= area.height);
        let all = rest + if has_icon { icon_high } else { 0.0 };
        let mut y = (area.y + ((area.height - all) * 0.5).max(space::INNER)).round();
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
        let (buttons, _) = self.button_rows(font, middle, (y + space::EDGE).round(), wide);
        Places {
            icon,
            title,
            words,
            buttons,
            height: all,
        }
    }

    /// Where the buttons are when it is shown in `area`.
    #[must_use]
    pub fn button_places(&self, font: &Font, area: Rect) -> Vec<Rect> {
        self.places(font, area).buttons
    }

    /// Shows it in `area`. `state` says how a button looks, by its number.
    pub fn paint_at(
        &self,
        canvas: &mut Canvas,
        font: &Font,
        t: &Theme,
        area: Rect,
        state: impl Fn(usize) -> State,
    ) {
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
        for (at, (place, label)) in places.buttons.into_iter().zip(&self.buttons).enumerate() {
            let face = Face::text(label);
            parts::button(canvas, font, t, place, face, Variant::Secondary, state(at));
        }
    }

    fn button_at(&self, font: &Font, area: Rect, point: Vec2) -> Option<usize> {
        self.button_places(font, area)
            .iter()
            .position(|place| place.contains(point))
    }
}

impl Widget for EmptyState {
    fn cursor(&self, _bounds: Rect, _point: Vec2) -> Option<Cursor> {
        self.over.map(|_| Cursor::Pointer)
    }

    fn focusable(&self) -> bool {
        !self.buttons.is_empty()
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.button_places(&Font::ui(), bounds);
        let buttons = self
            .buttons
            .iter()
            .zip(places)
            .map(|(label, place)| AccessNode::new(Role::Button, label.as_str(), place));
        Some(
            AccessNode::new(Role::Group, self.title.as_str(), bounds)
                .describing(self.description.as_str())
                .with_children(buttons),
        )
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
        let state = |at: usize| {
            let is_over = self.over == Some(at);
            let state = match self.down {
                Some(down) if down == at && is_over => State::Pressed,
                Some(_) => State::Rest,
                None => State::over(is_over && ctx.hovered),
            };
            state.unless_off(!ctx.enabled)
        };
        self.paint_at(ctx.canvas, ctx.font, ctx.theme, ctx.bounds, state);
        if ctx.focus_visible()
            && let Some(place) = self.button_places(ctx.font, ctx.bounds).get(self.at)
        {
            parts::ring(ctx.canvas, ctx.theme, *place, corner::BUTTON);
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.buttons.is_empty() {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = self.button_at(&ctx.font, ctx.bounds, pointer.position);
                match pointer.phase {
                    Phase::Move if over != self.over => {
                        self.over = over;
                        ctx.redraw();
                    }
                    Phase::Down if pointer.button == MouseButton::Left && over.is_some() => {
                        self.over = over;
                        self.down = over;
                        ctx.capture();
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Up if self.down.is_some() => {
                        let down = self.down.take();
                        ctx.release();
                        if let Some(at) = over.filter(|_| over == down) {
                            self.at = at;
                            ctx.emit(Action::Selected(at));
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    Phase::Cancel => self.down = None,
                    _ => {}
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused => {
                let last = self.buttons.len() - 1;
                self.at = match key {
                    Key::Enter | Key::KeypadEnter | Key::Space => {
                        ctx.emit(Action::Selected(self.at.min(last)));
                        self.at
                    }
                    Key::Left | Key::Up => self.at.saturating_sub(1),
                    Key::Right | Key::Down => (self.at + 1).min(last),
                    _ => return,
                };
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

    fn nothing_selected() -> EmptyState {
        EmptyState::new(
            "inspect",
            "Nothing selected",
            "Select an entity in the view or in the tree of the scene.",
        )
        .with_button("Add One")
    }

    #[test]
    fn its_parts_stand_below_each_other_in_the_middle() {
        let font = Font::ui();
        let area = Rect::new(40.0, 20.0, 240.0, 400.0);
        let places = nothing_selected().places(&font, area);
        let (icon, button) = (places.icon.expect("the icon"), places.buttons[0]);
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

    #[test]
    fn its_buttons_stand_beside_each_other_and_go_below_in_a_narrow_panel() {
        let font = Font::ui();
        let state = nothing_selected()
            .with_button("Add Two of Them")
            .with_button("Add a Whole Row of Them");
        let inside = |area: Rect, places: &[Rect]| {
            places
                .iter()
                .all(|place| place.x >= area.x && place.right() <= area.right())
        };
        let wide = Rect::new(0.0, 0.0, 800.0, 400.0);
        let places = state.button_places(&font, wide);
        assert!(inside(wide, &places) && places[0].y == places[1].y);
        assert!(places[0].right() < places[1].x);

        let narrow = Rect::new(0.0, 0.0, 150.0, 400.0);
        let places = state.button_places(&font, narrow);
        assert!(inside(narrow, &places), "{places:?}");
        assert!(places[0].bottom() < places[1].y && places[1].bottom() < places[2].y);
    }

    #[test]
    fn a_low_panel_goes_without_the_icon() {
        let font = Font::ui();
        let area = Rect::new(0.0, 0.0, 300.0, 110.0);
        let places = nothing_selected().places(&font, area);
        assert!(places.icon.is_none());
        assert!(places.title.y >= 0.0 && places.buttons[0].bottom() <= area.bottom());
    }
}
