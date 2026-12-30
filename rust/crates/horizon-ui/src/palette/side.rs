//! The part beside the rows: what the chosen row is, the steps it comes in, and what else can be done with it.
use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::Event;

use super::CommandPalette;
use crate::accessibility::{AccessNode, Role};
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, State, control, height, icon, line, space, text};
use crate::{Action, EventCtx, Paint, Theme, Widget};

/// How wide it is.
pub(super) const WIDE: f32 = 224.0;
const EDGE: f32 = space::EDGE;
/// The height of a line of its small text.
const LINE: f32 = text::SMALL * 1.4;
/// The height of a fact.
const FACT: f32 = text::SMALL * 1.8;

/// A line for a password beside the rows. What is typed there is a bullet for each letter, never copied and never read aloud.
/// [`CommandPalette::secret`] says it to the program.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteSecret {
    /// What it is the password of. What was typed stays only as long as this is the same.
    pub id: String,
    pub title: String,
    /// The words in the empty line.
    pub hint: String,
    /// The words of a check below it, which begins unchecked. Without words there is none.
    pub keeps: String,
}

/// What stands beside the rows of a [`CommandPalette`]. A program gives another one with every [`Action::Selected`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaletteSide {
    pub title: String,
    /// The quiet words below the title: what it belongs to.
    pub under: String,
    /// Names with what belongs to each, one below the other.
    pub facts: Vec<(String, String)>,
    /// Tab goes there first, and Enter there presses the first button.
    pub secret: Option<PaletteSecret>,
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
    Secret,
    Keeps,
    Step(usize),
    Button(usize),
}

pub(super) struct SidePlaces {
    title: Rect,
    under: Rect,
    facts: Vec<Rect>,
    secret_title: Rect,
    pub secret: Rect,
    pub keeps: Rect,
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
        let has_secret = self.secret.is_some();
        let has_keeps = self.secret.as_ref().is_some_and(|secret| !secret.keeps.is_empty());
        if has_secret {
            next(space::NEAR);
        }
        let secret_title = next(if has_secret { height::CHIP } else { 0.0 });
        let secret = next(if has_secret { height::BUTTON } else { 0.0 });
        let keeps = next(if has_keeps { height::BUTTON } else { 0.0 });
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
            secret_title,
            secret,
            keeps,
            says,
            steps_title,
            steps,
            buttons_title,
            buttons: buttons.collect(),
        }
    }
}

fn secret_of(side: Option<&PaletteSide>) -> Option<&PaletteSecret> {
    side?.secret.as_ref()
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
    /// What was typed as a secret stays while the new side asks for the same one.
    pub fn set_side(&mut self, side: Option<PaletteSide>) {
        self.is_other |= side.is_some() != self.side.is_some();
        let is_same = self.secret_id().is_some() && self.secret_id() == secret_of(side.as_ref()).map(|secret| &*secret.id);
        if !is_same {
            self.wipe_secret();
        }
        self.side = side;
        if let Some(secret) = secret_of(self.side.as_ref()) {
            self.secret.set_placeholder(secret.hint.clone());
        }
        let stops = self.stops();
        self.at = self.at.filter(|at| is_same && matches!(at, Part::Secret | Part::Keeps) && stops.contains(at));
    }

    fn secret_id(&self) -> Option<&str> {
        secret_of(self.side.as_ref()).map(|secret| &*secret.id)
    }

    /// The secret that was typed beside the rows, behind the id of what it belongs to. None if none is asked for.
    #[must_use]
    pub fn secret(&self) -> Option<(&str, &str)> {
        Some((self.secret_id()?, self.secret.text()))
    }

    /// Whether the check below the secret is on.
    #[must_use]
    pub fn keeps_secret(&self) -> bool {
        self.keeps && self.stops().contains(&Part::Keeps)
    }

    /// Gives the line of the secret the keyboard, if there is one.
    pub fn go_to_secret(&mut self) {
        if self.secret_id().is_some() {
            self.at = Some(Part::Secret);
            self.secret.select_all();
        }
    }

    pub(super) fn wipe_secret(&mut self) {
        self.secret.set_text("");
        self.keeps = false;
    }

    /// Where Tab goes, one after the other.
    fn stops(&self) -> Vec<Part> {
        let secret = secret_of(self.side.as_ref());
        let keeps = secret.filter(|secret| !secret.keeps.is_empty()).map(|_| Part::Keeps);
        let many = self.side.as_ref().map_or(0, |side| side.buttons.len());
        secret.map(|_| Part::Secret).into_iter().chain(keeps).chain((0..many).map(Part::Button)).collect()
    }

    pub(super) fn has_stops(&self) -> bool {
        !self.stops().is_empty()
    }

    /// The line of the secret, without a size if there is none.
    pub(super) fn secret_place(&self, area: Rect) -> Rect {
        let side = self.side.as_ref().filter(|side| side.secret.is_some());
        side.map_or(Rect::default(), |side| side.places(area, self.line.part).secret)
    }

    /// Hands an event to the line of the secret. Whether it took it.
    pub(super) fn ask_secret(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let area = self.secret_place(self.places(ctx.bounds).side);
        let mut child = ctx.nested(area);
        self.secret.event(&mut child, event);
        let _ = child.take_actions();
        let took_it = child.consumed();
        ctx.absorb(child);
        took_it
    }

    #[must_use]
    pub fn side(&self) -> Option<&PaletteSide> {
        self.side.as_ref()
    }

    pub(super) fn side_part_at(&self, area: Rect, at: Vec2) -> Option<Part> {
        let places = self.side.as_ref()?.places(area, self.line.part);
        let step = places.steps.iter().position(|place| place.contains(at)).map(Part::Step);
        // In a low window the steps may reach below the buttons, which stand in front.
        let button = places.buttons.iter().position(|place| place.contains(at)).map(Part::Button);
        let secret = places.secret.contains(at).then_some(Part::Secret);
        button.or(secret).or(places.keeps.contains(at).then_some(Part::Keeps)).or(step)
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

    /// From the line that is typed in to the secret and the buttons, and behind the last one back to it.
    pub(super) fn step_part(&mut self, is_back: bool) {
        let stops = self.stops();
        let now = self.at.and_then(|at| stops.iter().position(|&stop| stop == at));
        self.at = match now {
            None if is_back => stops.last().copied(),
            None => stops.first().copied(),
            Some(now) if is_back => now.checked_sub(1).map(|now| stops[now]),
            Some(now) => stops.get(now + 1).copied(),
        };
        if self.at == Some(Part::Secret) {
            self.secret.select_all();
        }
    }

    /// Presses the button that Tab went to, or the first one for a secret. Whether there is one.
    pub(super) fn press_button(&mut self, ctx: &mut EventCtx) -> bool {
        let at = match self.at {
            Some(Part::Button(at)) => at,
            Some(Part::Secret | Part::Keeps) => 0,
            Some(Part::Step(_)) | None => return false,
        };
        let button = self.side.as_ref().and_then(|side| side.buttons.get(at));
        if let Some((id, _)) = button {
            ctx.emit(Action::Custom(id.clone()));
        }
        button.is_some()
    }

    pub(super) fn press_side(&mut self, ctx: &mut EventCtx, area: Rect, at: Vec2) {
        match self.side_part_at(area, at) {
            Some(Part::Step(step)) => self.set_step(ctx, step),
            Some(Part::Button(button)) => {
                self.at = Some(Part::Button(button));
                self.press_button(ctx);
                self.at = None;
            }
            Some(Part::Keeps) => {
                self.at = Some(Part::Keeps);
                self.keeps = !self.keeps;
            }
            Some(Part::Secret) | None => {}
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
        let secret = side.secret.as_ref().map(|secret| {
            let line = AccessNode::new(Role::PasswordInput, &*secret.title, places.secret).describing(&*secret.hint);
            let has_keeps = !secret.keeps.is_empty();
            let keeps = has_keeps.then(|| AccessNode::new(Role::CheckBox, &*secret.keeps, places.keeps).checked(self.keeps));
            std::iter::once(line).chain(keeps)
        });
        let steps = (!side.steps.is_empty())
            .then(|| AccessNode::new(Role::ListBox, &*side.steps_title, places.steps_title).with_children(steps));
        let buttons = side.buttons.iter().zip(&places.buttons);
        let buttons = buttons.map(|((_, name), place)| AccessNode::new(Role::Button, &**name, *place).describing(&*side.buttons_title));
        let parts: Vec<_> = secret.into_iter().flatten().chain(steps).chain(buttons).collect();
        let facts = side.facts.iter().map(|(name, says)| format!("{name}: {says}"));
        let says = std::iter::once(side.under.clone()).chain(facts).chain([side.says.clone()]).filter(|said| !said.is_empty());
        let says = says.collect::<Vec<_>>().join(". ");
        Some(AccessNode::new(Role::Group, &*side.title, area).describing(says).with_children(parts))
    }

    /// The line of the secret with its title and its check.
    pub(super) fn draw_secret(&self, ctx: &mut Paint<'_>, area: Rect, over: Option<Vec2>) {
        let Some((side, secret)) = self.side.as_ref().and_then(|side| Some((side, side.secret.as_ref()?))) else { return };
        let places = side.places(area, self.line.part);
        let over = over.and_then(|at| self.side_part_at(area, at));
        let (font, theme, is_focused) = (&Font::ui(), ctx.theme, ctx.focused);
        // In a low window it ends behind the buttons.
        let bottom = if side.buttons.is_empty() { area.bottom() } else { places.buttons_title.y };
        let room = Rect::new(area.x, area.y, area.width, (bottom - area.y).max(0.0));
        ctx.canvas.clipped(room, |canvas| {
            parts::word(canvas, font, places.secret_title, &secret.title, text::SMALL, theme.quiet());
            self.secret.paint(&mut Paint {
                canvas,
                bounds: places.secret,
                font,
                focused: is_focused && self.at == Some(Part::Secret),
                hovered: over == Some(Part::Secret),
                ..*ctx
            });
            if secret.keeps.is_empty() {
                return;
            }
            let place = places.keeps;
            let tick = Rect::new(place.x, place.center().y - control::SWATCH * 0.5, control::SWATCH, control::SWATCH);
            parts::tick(canvas, theme, tick, false, self.keeps, State::over(over == Some(Part::Keeps)));
            if self.at == Some(Part::Keeps) {
                canvas.stroke_rect(tick.expand(line::MARK), theme.radius(crate::look::corner::FIELD), line::MARK, theme.accent);
            }
            let x = tick.right() + space::INNER;
            let words = Rect::new(x, place.y, (place.right() - x).max(0.0), place.height);
            parts::word(canvas, font, words, &secret.keeps, text::SMALL, theme.ink());
        });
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
                if self.at == Some(Part::Button(at)) {
                    canvas.stroke_rect(*place, theme.radius(crate::look::corner::BUTTON), line::MARK, theme.accent);
                }
            }
        });
    }
}
