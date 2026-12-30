//! The part beside the rows: what the chosen row is, the steps it comes in, and what else can be done with it.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};

use super::CommandPalette;
use crate::accessibility::{AccessNode, Role};
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, State, height, icon, line, space, text};
use crate::{Action, EventCtx, Theme};

/// How wide it is.
pub(super) const WIDE: f32 = 224.0;
const EDGE: f32 = space::EDGE;
/// The height of a line of its small text.
const LINE: f32 = text::SMALL * 1.4;
/// The height of a fact.
const FACT: f32 = text::SMALL * 1.8;

/// What stands beside the rows of a [`CommandPalette`]. A program gives another one with every [`Action::Selected`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteSide {
    pub title: String,
    /// The quiet words below the title: what it belongs to.
    pub under: String,
    /// Names with what belongs to each, one below the other.
    pub facts: Vec<(String, String)>,
    /// What it is, in a sentence or two.
    pub says: String,
    pub steps_title: String,
    /// The steps it comes in, one of which is taken with the row, and quiet words behind each. Left and Right go through them.
    pub steps: Vec<(String, String)>,
    pub step: usize,
    pub buttons_title: String,
    /// What else can be done, each with the id that [`Action::Custom`] gives. Tab goes there.
    pub buttons: Vec<(String, String)>,
}

/// What of it somebody points at or has gone to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Step(usize),
    Button(usize),
}

pub(super) struct SidePlaces {
    title: Rect,
    under: Rect,
    facts: Vec<Rect>,
    says: Vec<(String, Rect)>,
    steps_title: Rect,
    pub steps: Vec<Rect>,
    buttons_title: Rect,
    pub buttons: Vec<Rect>,
}

impl PaletteSide {
    /// Where its parts are in `area`. The buttons stand at the lower edge.
    pub(super) fn places(&self, area: Rect, row: f32) -> SidePlaces {
        let (x, wide) = (area.x + EDGE, (area.width - EDGE * 2.0).max(0.0));
        let mut y = area.y + space::GAP;
        let mut next = |high: f32| {
            let place = Rect::new(x, y, wide, high);
            y += high;
            place
        };
        let title = next(height::CHIP);
        let under = next(if self.under.is_empty() { 0.0 } else { LINE });
        if !self.facts.is_empty() {
            next(space::NEAR);
        }
        let facts = self.facts.iter().map(|_| next(FACT)).collect();
        let lines = if self.says.is_empty() {
            Vec::new()
        } else {
            next(space::NEAR);
            parts::wrap(&Font::ui(), &self.says, text::SMALL, wide)
        };
        let says = lines.into_iter().map(|said| (said, next(LINE))).collect();
        next(space::GAP);
        let steps_title = next(if self.steps.is_empty() { 0.0 } else { height::CHIP });
        // A step is lit a little wider than the words are.
        let steps = self.steps.iter().map(|_| next(row).expand_x(space::INNER)).collect();
        let many = self.buttons.len() as f32;
        let mut y = area.bottom() - space::GAP - many * height::BUTTON - (many - 1.0).max(0.0) * space::TIGHT;
        let buttons_title = Rect::new(x, y - height::CHIP, wide, height::CHIP);
        let buttons = self.buttons.iter().map(|_| {
            let place = Rect::new(x, y, wide, height::BUTTON);
            y += height::BUTTON + space::TIGHT;
            place
        });
        SidePlaces {
            title,
            under,
            facts,
            says,
            steps_title,
            steps,
            buttons_title,
            buttons: buttons.collect(),
        }
    }
}

/// The same place, wider by `by` at both sides.
trait Wider {
    fn expand_x(self, by: f32) -> Self;
}

impl Wider for Rect {
    fn expand_x(self, by: f32) -> Self {
        Self::new(self.x - by, self.y, self.width + by * 2.0, self.height)
    }
}

impl CommandPalette {
    /// Has something stand beside the rows, or nothing. The step that somebody went to is a part of it, so a program gives it back.
    pub fn set_side(&mut self, side: Option<PaletteSide>) {
        self.is_other |= side.is_some() != self.side.is_some();
        self.side = side;
        self.at_button = None;
    }

    #[must_use]
    pub fn side(&self) -> Option<&PaletteSide> {
        self.side.as_ref()
    }

    fn side_part_at(&self, area: Rect, at: Vec2) -> Option<Part> {
        let places = self.side.as_ref()?.places(area, self.line.part);
        let step = places.steps.iter().position(|place| place.contains(at)).map(Part::Step);
        // In a low window the steps may reach below the buttons, which stand in front.
        places.buttons.iter().position(|place| place.contains(at)).map(Part::Button).or(step)
    }

    /// Goes to a step, and says so if it is another one.
    fn set_step(&mut self, ctx: &mut EventCtx, step: usize) {
        if let Some(side) = self.side.as_mut().filter(|side| side.step != step && step < side.steps.len()) {
            side.step = step;
            ctx.emit(Action::Custom(Self::STEPPED.to_owned()));
        }
    }

    /// Whether there are steps that Left and Right go through.
    pub(super) fn step_side(&mut self, ctx: &mut EventCtx, by: isize) -> bool {
        let Some(side) = self.side.as_ref().filter(|side| !side.steps.is_empty()) else {
            return false;
        };
        let step = side.step.saturating_add_signed(by).min(side.steps.len() - 1);
        self.set_step(ctx, step);
        true
    }

    /// From the line that is typed in to the first button, and behind the last one back to it.
    pub(super) fn step_button(&mut self, is_back: bool) {
        let many = self.side.as_ref().map_or(0, |side| side.buttons.len());
        self.at_button = match self.at_button {
            _ if many == 0 => None,
            None => Some(if is_back { many - 1 } else { 0 }),
            Some(at) if is_back => at.checked_sub(1),
            Some(at) => Some(at + 1).filter(|&at| at < many),
        };
    }

    /// Presses the button that Tab went to. Whether there is one.
    pub(super) fn press_button(&mut self, ctx: &mut EventCtx) -> bool {
        let button = self.at_button.and_then(|at| self.side.as_ref()?.buttons.get(at));
        if let Some((id, _)) = button {
            ctx.emit(Action::Custom(id.clone()));
        }
        button.is_some()
    }

    pub(super) fn press_side(&mut self, ctx: &mut EventCtx, area: Rect, at: Vec2) {
        match self.side_part_at(area, at) {
            Some(Part::Step(step)) => self.set_step(ctx, step),
            Some(Part::Button(button)) => {
                self.at_button = Some(button);
                self.press_button(ctx);
                self.at_button = None;
            }
            None => {}
        }
    }

    pub(super) fn side_is_pressable(&self, area: Rect, at: Vec2) -> bool {
        self.side_part_at(area, at).is_some()
    }

    pub(super) fn side_node(&self, area: Rect) -> Option<AccessNode> {
        let side = self.side.as_ref()?;
        let places = side.places(area, self.line.part);
        let steps = side.steps.iter().zip(&places.steps).enumerate().map(|(at, ((name, says), place))| {
            AccessNode::new(Role::ListBoxOption, &**name, *place)
                .describing(&**says)
                .selected(at == side.step)
                .placed(at, side.steps.len())
        });
        let steps = (!side.steps.is_empty())
            .then(|| AccessNode::new(Role::ListBox, &*side.steps_title, places.steps_title).with_children(steps));
        let buttons = side.buttons.iter().zip(&places.buttons);
        let buttons = buttons.map(|((_, name), place)| AccessNode::new(Role::Button, &**name, *place).describing(&*side.buttons_title));
        let parts: Vec<_> = steps.into_iter().chain(buttons).collect();
        let facts = side.facts.iter().map(|(name, says)| format!("{name}: {says}"));
        let says = std::iter::once(side.under.clone()).chain(facts).chain([side.says.clone()]).filter(|said| !said.is_empty());
        let says = says.collect::<Vec<_>>().join(". ");
        Some(AccessNode::new(Role::Group, &*side.title, area).describing(says).with_children(parts))
    }

    pub(super) fn draw_side(&self, canvas: &mut Canvas, font: &Font, theme: &Theme, area: Rect, over: Option<Vec2>) {
        let Some(side) = &self.side else { return };
        let places = side.places(area, self.line.part);
        let over = over.and_then(|at| self.side_part_at(area, at));
        canvas.fill_rect(Rect::new(area.x, area.y, line::THIN, area.height), theme.line());
        canvas.clipped(area, |canvas| {
            parts::word(canvas, font, places.title, &side.title, text::NAME, theme.ink());
            parts::word(canvas, font, places.under, &side.under, text::SMALL, theme.quiet());
            for ((name, says), place) in side.facts.iter().zip(&places.facts) {
                let end = parts::word(canvas, font, *place, name, text::SMALL, theme.quiet()) + space::GAP;
                let rest = Rect::new(end, place.y, (place.right() - end).max(0.0), place.height);
                parts::word_at_end(canvas, font, rest, says, text::SMALL, theme.ink());
            }
            for (said, place) in &places.says {
                parts::word(canvas, font, *place, said, text::SMALL, theme.ink());
            }
            parts::word(canvas, font, places.steps_title, &side.steps_title, text::SMALL, theme.quiet());
            for (at, ((name, says), place)) in side.steps.iter().zip(&places.steps).enumerate() {
                let is_it = at == side.step;
                parts::row(canvas, theme, *place, is_it, f32::from(over == Some(Part::Step(at))));
                let sign = Rect::new(place.x + space::TIGHT, place.y, icon::USUAL, place.height);
                if is_it {
                    parts::sign(canvas, sign, Icon::CHECK, icon::USUAL, theme.chosen_ink());
                }
                let x = sign.right() + space::NEAR;
                let room = Rect::new(x, place.y, (place.right() - space::INNER - x).max(0.0), place.height);
                let end = parts::word(canvas, font, room, name, text::NAME, theme.ink()) + space::GAP;
                let rest = Rect::new(end, place.y, (room.right() - end).max(0.0), place.height);
                parts::word_at_end(canvas, font, rest, says, text::SMALL, theme.quiet());
            }
            if side.buttons.is_empty() {
                return;
            }
            // In a low window the steps end behind them.
            let ground = Rect::new(area.x + line::THIN, places.buttons_title.y, area.width, area.bottom() - places.buttons_title.y);
            canvas.fill_rect(ground, theme.popup());
            parts::word(canvas, font, places.buttons_title, &side.buttons_title, text::SMALL, theme.quiet());
            for (at, ((_, name), place)) in side.buttons.iter().zip(&places.buttons).enumerate() {
                let state = State::over(over == Some(Part::Button(at)));
                parts::button(canvas, font, theme, *place, Face::text(name).at(text::SIDE), Variant::Secondary, state);
                if self.at_button == Some(at) {
                    canvas.stroke_rect(*place, theme.radius(crate::look::corner::BUTTON), line::MARK, theme.accent);
                }
            }
        });
    }
}
