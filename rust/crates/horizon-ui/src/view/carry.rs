//! Lines of a list that go with the pointer and land on another one, and cards that go out of the view.

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, Modifiers, MouseButton, Phase};

use super::parts::Hosted;
use super::{Said, Spot, View, ViewModel};
use crate::EventCtx;
use crate::lists::{Carried, Landing};

/// How far the pointer goes with its button down before a press is a drag.
const LIFTS: f32 = 5.0;
/// So many lines go past in a second while something is held at an edge.
const PAST: f32 = 14.0;

/// A line that was pressed and could go with the pointer.
#[derive(Clone, Copy, Debug)]
pub(super) struct Carry {
    list: &'static str,
    from: usize,
    press: Vec2,
    at: Vec2,
    keys: Modifiers,
    /// The pointer went far enough.
    is_lifted: bool,
}

/// A line that goes with the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Held {
    pub list: &'static str,
    pub line: usize,
    pub at: Vec2,
    pub keys: Modifiers,
}

impl<M: ViewModel> View<M> {
    /// The line of a list at a point, `Some(None)` below the last one, and `None` beside the list.
    pub fn line_under(
        &self,
        bounds: Rect,
        list: &'static str,
        point: Vec2,
    ) -> Option<Option<usize>> {
        let area = self.place_of(bounds, Spot::List(list))?;
        area.contains(point)
            .then(|| self.list(list)?.at(area, point))
    }

    /// The line that somebody drags, for whoever has the view beside others where it could land.
    pub fn held(&self) -> Option<Held> {
        let carry = self.carry.filter(|carry| carry.is_lifted)?;
        Some(Held { list: carry.list, line: carry.from, at: carry.at, keys: carry.keys })
    }

    /// Where a point is over a list, for [`ViewModel::lands_at`]: the line with how far down in it the point is, and `Some(None)` below
    /// the last one.
    fn over(&self, bounds: Rect, list: &'static str, point: Vec2) -> Option<Option<(usize, f32)>> {
        let line = self.line_under(bounds, list, point)?;
        let area = self.place_of(bounds, Spot::List(list))?;
        let list = self.list(list)?;
        Some(line.map(|line| (line, list.share_of(area, line, point))))
    }

    /// Lets the lines of a list go past by so many when something from elsewhere is held at its upper or its lower edge.
    pub fn scroll_at_edge(&mut self, bounds: Rect, list: &'static str, point: Vec2, lines: f32) {
        let spot = Spot::List(list);
        let area = self.place_of(bounds, spot);
        if let (Some(area), Some(Hosted::List(list))) = (area, self.hosted_mut(spot)) {
            list.scroll_at_edge(area, point, lines);
        }
    }

    /// The line that a press may be the beginning of a drag of.
    pub(super) fn could_carry(
        &self,
        bounds: Rect,
        point: Vec2,
        button: MouseButton,
        event: &Event,
    ) -> Option<Carry> {
        let mods = event.modifiers;
        if button != MouseButton::Left || mods.shift || mods.primary() {
            return None;
        }
        let (spot @ Spot::List(name), area) = self.under(bounds, point)? else {
            return None;
        };
        let from = match self.hosted(spot)? {
            Hosted::List(list) => list.line_to_carry(area, point)?,
            Hosted::Cards(cards) => cards.card_at(area, point)?,
            _ => return None,
        };
        self.model.carries(name, from)?;
        Some(Carry {
            list: name,
            from,
            press: point,
            at: point,
            keys: mods,
            is_lifted: false,
        })
    }

    /// Has the pointer until it is let go.
    pub(super) fn hold(&mut self, ctx: &mut EventCtx, carry: Option<Carry>) {
        if carry.is_some() {
            ctx.capture();
        }
        self.carry = carry;
    }

    /// Whether an event is one of a drag.
    pub(super) fn carry_takes(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(mut carry) = self.carry else {
            return false;
        };
        let point = match &event.event {
            InputEvent::MouseMotion(point) => *point,
            InputEvent::Pointer(pointer) => match pointer.phase {
                Phase::Move => pointer.position,
                Phase::Up | Phase::Cancel => {
                    self.put_down(ctx, pointer.phase == Phase::Up);
                    // Who only pressed goes on as if nothing had been held.
                    return carry.is_lifted;
                }
                Phase::Down => return true,
            },
            InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            } if carry.is_lifted => {
                self.put_down(ctx, false);
                ctx.consume();
                return true;
            }
            _ => return false,
        };
        (carry.at, carry.keys) = (point, event.modifiers);
        if !carry.is_lifted && point.distance(carry.press) >= LIFTS {
            carry.is_lifted = true;
            if let Some(Hosted::Cards(cards)) = self.hosted_mut(Spot::List(carry.list)) {
                cards.let_be();
            }
            self.hear(ctx, carry.list, Said::Lifted(carry.from));
            self.settle();
        }
        self.carry = Some(carry);
        self.show_carried(ctx.bounds);
        ctx.consume();
        ctx.redraw();
        true
    }

    /// Where what is held would land.
    fn landing(&self, bounds: Rect, carry: &Carry) -> Option<(Option<usize>, Landing)> {
        let over = self.over(bounds, carry.list, carry.at)?;
        let lands = self.model.lands_at(carry.list, over, carry.keys.primary())?;
        let over = over.map(|(line, _)| line);
        Some((over, lands))
    }

    fn show_carried(&mut self, bounds: Rect) {
        let Some(carry) = self.carry.filter(|carry| carry.is_lifted) else {
            return;
        };
        let lands = self.landing(bounds, &carry).map(|(_, lands)| lands);
        let says = self.model.carries(carry.list, carry.from);
        let says = says.unwrap_or_default();
        let is_copy = carry.keys.primary() && lands.is_some();
        let carried = Carried {
            at: carry.at,
            says: if is_copy { format!("+ {says}") } else { says },
            lands,
        };
        if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(carry.list)) {
            list.carry(Some(carried));
        }
    }

    /// Ends a drag, and lets what was held land when `lands`.
    fn put_down(&mut self, ctx: &mut EventCtx, lands: bool) {
        let Some(carry) = self.carry.take() else {
            return;
        };
        ctx.release();
        if !carry.is_lifted {
            return;
        }
        self.held = None;
        if let Some(Hosted::List(list)) = self.hosted_mut(Spot::List(carry.list)) {
            list.carry(None);
        }
        ctx.redraw();
        if !lands {
            return;
        }
        if let Some((over, lands)) = self.landing(ctx.bounds, &carry) {
            let (keys, copies) = (carry.keys, carry.keys.primary());
            self.hear(ctx, carry.list, Said::Dropped { over, lands, copies, keys });
        } else if !ctx.bounds.contains(carry.at) {
            self.hear(ctx, carry.list, Said::DroppedOutside(carry.at, carry.keys));
        }
    }

    /// Lines go past as long as something is held at an edge.
    pub(super) fn carry_on(&mut self, ctx: &mut EventCtx, dt: f32) {
        let Some(carry) = self.carry.filter(|carry| carry.is_lifted) else {
            return;
        };
        let spot = Spot::List(carry.list);
        let area = self.place_of(ctx.bounds, spot);
        let (Some(area), Some(Hosted::List(list))) = (area, self.hosted_mut(spot)) else {
            return;
        };
        if list.scroll_at_edge(area, carry.at, PAST * dt) {
            self.show_carried(ctx.bounds);
            ctx.redraw();
            ctx.request_smooth();
        }
    }
}
