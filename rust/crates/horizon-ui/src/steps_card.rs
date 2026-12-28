//! A card that leads through something in steps, such as a first lesson. It stands beside what somebody works on.

use std::sync::Arc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Font, TextLayout, TextOptions, TextWrap};
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{Face, Icon, State, Variant, corner, height, icon, parts, space, text};
use crate::theme::Elevation;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// How far the words are from the left edge, behind the mark of their step.
const WORDS_X: f32 = space::EDGE + icon::USUAL + space::GAP;
/// The mark of a step that isn't done yet.
const POINT: f32 = 4.0;

/// One thing to do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    /// How it is done. Only the step that is due says it.
    pub hint: String,
}

impl Step {
    #[must_use]
    pub fn new(title: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { title: title.into(), hint: hint.into() }
    }
}

/// The steps of something with what is done of them, a button and a cross. With the last step done the host sets [`done`](Self::done),
/// and it says that in place of the steps.
///
/// It reports [`Action::Pressed`] for the button and [`CLOSED`](Self::CLOSED) for the cross. A press leaves the keyboard where it is.
#[derive(Clone, Debug, Default)]
pub struct StepsCard {
    pub title: String,
    pub steps: Vec<Step>,
    /// How many of them are done.
    pub at: usize,
    /// What it says once all are done.
    pub done: String,
    /// The button at its foot. None without a word.
    pub button: String,
    pub sign: Option<Icon>,
    pub variant: Variant,
    over: Option<Part>,
    down: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Close,
    Button,
}

struct Places {
    /// The line with the title of each step, and its hint.
    steps: Vec<(Rect, Option<(Arc<TextLayout>, Vec2)>)>,
    done: Option<(Arc<TextLayout>, Vec2)>,
    button: Option<Rect>,
    /// Where it says which step it is.
    count: Rect,
    height: f32,
}

impl StepsCard {
    pub const CLOSED: &'static str = "steps.closed";

    #[must_use]
    pub fn new(title: impl Into<String>, steps: Vec<Step>) -> Self {
        Self { title: title.into(), steps, ..Self::default() }
    }

    #[must_use]
    pub fn is_done(&self) -> bool {
        self.at >= self.steps.len()
    }

    fn face(&self) -> Face<'_> {
        let face = Face::text(&self.button);
        match self.sign {
            Some(sign) => face.with_icon(sign),
            None => face,
        }
    }

    fn close_place(bounds: Rect) -> Rect {
        let edge = (height::BAR - height::BUTTON) * 0.5;
        Rect::new(bounds.right() - edge - height::BUTTON, bounds.y + edge, height::BUTTON, height::BUTTON)
    }

    fn places(&self, font: &Font, bounds: Rect) -> Places {
        let laid = |said: &str, x: f32, px: f32| {
            let options = TextOptions {
                max_width: Some((bounds.width - x - space::EDGE).max(1.0)),
                wrap: TextWrap::Word,
                ..TextOptions::default()
            };
            font.layout_shared(said, px, &options)
        };
        let mut y = bounds.y + height::BAR;
        let (mut steps, mut done) = (Vec::with_capacity(self.steps.len()), None);
        if self.is_done() {
            let words = laid(&self.done, space::EDGE, text::NAME);
            let at = Vec2::new(bounds.x + space::EDGE, y);
            y += words.size.y + space::EDGE;
            done = Some((words, at));
        } else {
            let line = font.line_height(text::NAME);
            for (number, step) in self.steps.iter().enumerate() {
                let title = Rect::new(bounds.x + WORDS_X, y, (bounds.width - WORDS_X - space::EDGE).max(0.0), line);
                y += line;
                let hint = (number == self.at && !step.hint.is_empty()).then(|| {
                    let words = laid(&step.hint, WORDS_X, text::SIDE);
                    let at = Vec2::new(title.x, y + space::HAIR);
                    y += words.size.y + space::HAIR;
                    (words, at)
                });
                y += space::GAP;
                steps.push((title, hint));
            }
            y += space::TIGHT;
        }
        let foot = Rect::new(bounds.x + space::EDGE, y, (bounds.width - space::EDGE * 2.0).max(0.0), height::BUTTON);
        let button = (!self.button.is_empty()).then(|| {
            let wide = parts::button_width(font, self.face(), self.variant).min(foot.width);
            Rect::new(foot.right() - wide, foot.y, wide, foot.height)
        });
        let has_foot = button.is_some() || !self.is_done();
        let count = Rect::new(foot.x, foot.y, (button.map_or(foot.right(), |button| button.x) - foot.x).max(0.0), foot.height);
        let bottom = if has_foot { foot.bottom() + space::EDGE } else { y };
        Places { steps, done, button, count, height: bottom - bounds.y }
    }

    fn part_at(&self, font: &Font, bounds: Rect, point: Vec2) -> Option<Part> {
        if Self::close_place(bounds).contains(point) {
            return Some(Part::Close);
        }
        self.places(font, bounds).button.filter(|button| button.contains(point)).map(|_| Part::Button)
    }

    fn state(&self, part: Part, is_hovered: bool) -> State {
        match self.down {
            Some(down) if down == part && self.over == Some(part) => State::Pressed,
            Some(_) => State::Rest,
            None => State::over(is_hovered && self.over == Some(part)),
        }
    }
}

impl Widget for StepsCard {
    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.places(font, Rect::new(0.0, 0.0, available.x, 0.0)).height)
    }

    fn focusable(&self) -> bool {
        !self.button.is_empty()
    }

    fn leaves_focus(&self) -> bool {
        true
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let places = self.places(&Font::ui(), bounds);
        let all = self.steps.len();
        let steps = self.steps.iter().zip(&places.steps).enumerate().map(|(number, (step, (place, _)))| {
            let hint = if number == self.at { step.hint.as_str() } else { "" };
            AccessNode::new(Role::Label, step.title.as_str(), *place).checked(number < self.at).placed(number, all).describing(hint)
        });
        let button = places.button.map(|place| AccessNode::new(Role::Button, self.button.as_str(), place));
        let close = AccessNode::new(Role::Button, format!("Close {}", self.title), Self::close_place(bounds));
        let says = if self.is_done() { self.done.clone() } else { format!("Step {} of {all}", self.at + 1) };
        Some(
            AccessNode::new(Role::Group, self.title.as_str(), bounds)
                .describing(says)
                .with_children(steps.chain(button).chain([close])),
        )
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (bounds, t, font) = (ctx.bounds, ctx.theme, ctx.font);
        let places = self.places(font, bounds);
        parts::lifted(ctx.canvas, t, bounds, t.popup_radius(corner::FLOAT), t.popup(), Elevation::E3);
        let close = Self::close_place(bounds);
        let title = Rect::new(bounds.x + space::EDGE, bounds.y, (close.x - bounds.x - space::EDGE - space::INNER).max(0.0), height::BAR);
        parts::word(ctx.canvas, parts::bold(), title, &self.title, text::NAME, t.ink());
        let state = self.state(Part::Close, ctx.hovered);
        parts::button(ctx.canvas, font, t, close, Face::icon(Icon::CLOSE), Variant::Ghost, state);
        let scale = ctx.canvas.pixel_scale();
        for (number, (place, hint)) in places.steps.iter().enumerate() {
            let mark = Rect::new(bounds.x + space::EDGE, place.y, icon::USUAL, place.height);
            match number.cmp(&self.at) {
                std::cmp::Ordering::Less => parts::sign(ctx.canvas, mark, Icon::CHECK, icon::USUAL, t.success),
                std::cmp::Ordering::Equal => ctx.canvas.circle(mark.center(), POINT, t.accent),
                std::cmp::Ordering::Greater => {
                    let ring = Rect::new(mark.center().x - POINT, mark.center().y - POINT, POINT * 2.0, POINT * 2.0);
                    ctx.canvas.stroke_rect(ring, POINT, 1.5, t.quiet());
                }
            }
            let ink = if number == self.at { t.ink() } else { t.quiet() };
            parts::word(ctx.canvas, font, *place, &self.steps[number].title, text::NAME, ink);
            if let Some((words, at)) = hint {
                ctx.canvas.draw_text(font, words, *at, text::SIDE, scale, t.quiet());
            }
        }
        if let Some((words, at)) = &places.done {
            ctx.canvas.draw_text(font, words, *at, text::NAME, scale, t.ink());
        } else {
            let says = format!("Step {} of {}", self.at + 1, self.steps.len());
            parts::word(ctx.canvas, font, places.count, &says, text::SIDE, t.quiet());
        }
        if let Some(button) = places.button {
            let state = self.state(Part::Button, ctx.hovered);
            parts::button(ctx.canvas, font, t, button, self.face(), self.variant, state);
            if ctx.focus_visible() {
                parts::ring(ctx.canvas, t, button, corner::BUTTON);
            }
        }
    }

    fn cursor(&self, _: Rect, _: Vec2) -> Option<Cursor> {
        self.over.map(|_| Cursor::Pointer)
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        Self::close_place(bounds).contains(point).then(|| "Close".to_owned())
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => {
                let over = self.part_at(&ctx.font, ctx.bounds, pointer.position);
                match pointer.phase {
                    Phase::Move if over != self.over => {
                        self.over = over;
                        ctx.redraw();
                    }
                    Phase::Down => {
                        if pointer.button == MouseButton::Left && over.is_some() {
                            (self.over, self.down) = (over, over);
                            ctx.capture();
                            ctx.redraw();
                        }
                        // What is below the card isn't meant.
                        ctx.consume();
                    }
                    Phase::Up | Phase::Cancel => {
                        let Some(down) = self.down.take() else { return };
                        ctx.release();
                        if over == Some(down) && pointer.phase == Phase::Up {
                            ctx.emit(match down {
                                Part::Close => Action::Custom(Self::CLOSED.into()),
                                Part::Button => Action::Pressed,
                            });
                        }
                        ctx.consume();
                        ctx.redraw();
                    }
                    _ => {}
                }
            }
            InputEvent::Key { key: Key::Enter | Key::KeypadEnter | Key::Space, down: true, repeat: false } if ctx.focused => {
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

    fn lesson() -> StepsCard {
        let step = |title: &str| Step::new(title, "What there is to do now, in a sentence that is longer than one line of the card.");
        let mut card = StepsCard::new("Make the hero jump higher", ["Open", "Change", "Save", "Play"].map(step).to_vec());
        card.button = "Play".into();
        card
    }

    #[test]
    fn only_the_step_that_is_due_says_how_it_is_done() {
        let font = Font::ui();
        let mut card = lesson();
        card.at = 1;
        let bounds = Rect::new(20.0, 10.0, 330.0, card.measure(&font, Vec2::new(330.0, 0.0)).y);
        let places = card.places(&font, bounds);
        let hints: Vec<_> = places.steps.iter().map(|(_, hint)| hint.is_some()).collect();
        assert_eq!(hints, [false, true, false, false]);
        let (words, at) = places.steps[1].1.as_ref().expect("the hint");
        assert!(at.y >= places.steps[1].0.bottom() && at.y + words.size.y < places.steps[2].0.y, "nothing lies on it");
        let button = places.button.expect("the button");
        assert!(button.y > places.steps[3].0.bottom() && bounds.bottom() > button.bottom() && button.right() < bounds.right());
    }

    #[test]
    fn it_says_what_was_done_once_all_is_done() {
        let font = Font::ui();
        let mut card = lesson();
        let tall = card.measure(&font, Vec2::new(330.0, 0.0)).y;
        card.at = 4;
        card.done = "The hero jumps higher.".into();
        card.button.clear();
        let places = card.places(&font, Rect::new(0.0, 0.0, 330.0, 0.0));
        assert!(card.is_done() && places.steps.is_empty() && places.done.is_some() && places.button.is_none());
        assert!(places.height < tall);
        let node = card.access_node(Rect::new(0.0, 0.0, 330.0, 100.0)).expect("a name");
        assert_eq!(node.description, "The hero jumps higher.");
        assert!(node.nameless().is_empty());
    }
}
