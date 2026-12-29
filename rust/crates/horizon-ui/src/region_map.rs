//! Land from above, cut into regions that say how they are, such as the cells of a large scene.
//!
//! The wheel zooms it, and the middle or the right button moves it. A rectangle that somebody draws, and a region that is pressed,
//! are said with [`Action::Custom`], which [`RegionMap::drawn`] reads, and [`Action::Selected`]. The map itself changes nothing.

use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use crate::accessibility::{AccessNode, Role};
use crate::look::{OFF, corner, line, parts, space, text};
use crate::overlay::FlatSight;
use crate::theme::Tone;
use crate::widget::Cursor;
use crate::{Action, EventCtx, Paint, Widget};

/// How many pixels a unit has at most, and how much further than all of the land one can go away.
const NEAREST: f32 = 8.0;
const FURTHEST: f32 = 0.5;
/// How much a notch of the wheel and a key change it.
const NOTCH: f32 = 1.2;
/// A press that moves less than this is meant for the region below it.
const STILL: f32 = 4.0;
/// Regions that are smaller than this on the screen stand without a gap between them.
const GAPS_FROM: f32 = 3.0;
/// From this size on, those that are used have an edge.
const EDGES_FROM: f32 = 8.0;
/// The room around the land when all of it is in sight.
const AROUND: f32 = 14.0;
const DRAWN: &str = "drawn:";

/// A part of the land.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    /// In the units of the land. Y goes down on the screen.
    pub area: Rect,
    /// Whether it is one of those that are used.
    pub is_on: bool,
    /// How it is, if there is anything to say of that. It has a mark in this color.
    pub tone: Tone,
    /// Its name and how it is, for the tooltip and for who can't see the map.
    pub says: String,
}

/// Where somebody is on the land, and where they look.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Eye {
    pub at: Vec2,
    pub faces: Vec2,
}

#[derive(Clone, Copy, Debug)]
enum Held {
    /// A rectangle from here, in the units of the land, and where it was begun on the screen.
    Draws { from: Vec2, begun: Vec2, to: Vec2 },
    Moves { last: Vec2 },
}

#[derive(Clone, Debug, Default)]
pub struct RegionMap {
    regions: Rc<[Region]>,
    land: Option<Rect>,
    eye: Option<Eye>,
    /// The rectangle that was asked for last.
    outline: Option<Rect>,
    /// How the land is seen. Without one all of it is in sight.
    sight: Option<FlatSight>,
    held: Option<Held>,
    /// The region that the keyboard is on.
    at: Option<usize>,
}

impl RegionMap {
    /// Another land is seen as a whole again.
    pub fn set_regions(&mut self, regions: Rc<[Region]>) {
        if Rc::ptr_eq(&self.regions, &regions) {
            return;
        }
        let land = regions.iter().map(|region| region.area).reduce(|all, area| all.union(area));
        if land != self.land {
            (self.land, self.sight, self.at) = (land, None, None);
        }
        self.regions = regions;
    }

    pub fn regions(&self) -> &[Region] {
        &self.regions
    }

    pub fn set_eye(&mut self, eye: Option<Eye>) {
        self.eye = eye;
    }

    pub fn set_outline(&mut self, outline: Option<Rect>) {
        self.outline = outline;
    }

    /// The rectangle of an [`Action::Custom`] of a map, in the units of the land.
    pub fn drawn(said: &str) -> Option<Rect> {
        let mut parts = said.strip_prefix(DRAWN)?.split(',').map(|part| part.parse::<f32>().ok().filter(|part| part.is_finite()));
        let area = Rect::new(parts.next()??, parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(area)
    }

    fn whole(&self, bounds: Rect) -> FlatSight {
        let land = self.land.unwrap_or(Rect::new(0.0, 0.0, 1.0, 1.0));
        let room = bounds.expand(-AROUND);
        let zoom = (room.width / land.width.max(1.0)).min(room.height / land.height.max(1.0)).clamp(f32::EPSILON, NEAREST);
        FlatSight { origin: bounds.center() - land.center() * zoom, zoom, is_up: false }
    }

    fn seen(&self, bounds: Rect) -> FlatSight {
        self.sight.unwrap_or_else(|| self.whole(bounds))
    }

    /// The smallest region there, since large ones can lie below others.
    fn region_at(&self, bounds: Rect, point: Vec2) -> Option<usize> {
        let place = self.seen(bounds).place(point);
        let size = |at: &usize| self.regions[*at].area.width * self.regions[*at].area.height;
        let under = (0..self.regions.len()).filter(|at| self.regions[*at].area.contains(place));
        under.min_by(|one, other| size(one).total_cmp(&size(other)))
    }

    /// What is at `point` stays there.
    fn zoom_at(&mut self, ctx: &mut EventCtx, point: Vec2, by: f32) {
        let (before, whole) = (self.seen(ctx.bounds), self.whole(ctx.bounds));
        let zoom = (before.zoom * by).clamp(whole.zoom * FURTHEST, NEAREST.max(whole.zoom));
        let place = before.place(point);
        self.sight = Some(FlatSight { origin: point - place * zoom, zoom, is_up: false });
        ctx.redraw();
    }

    fn drawing(&self) -> Option<Rect> {
        let Some(Held::Draws { from, to, .. }) = self.held else { return None };
        let (low, high) = (from.min(to), from.max(to));
        Some(Rect::new(low.x, low.y, high.x - low.x, high.y - low.y))
    }

    fn let_go(&mut self, ctx: &mut EventCtx) {
        self.held = None;
        ctx.release();
        ctx.redraw();
    }

    fn pointer(&mut self, ctx: &mut EventCtx, phase: Phase, button: MouseButton, point: Vec2) {
        let sight = self.seen(ctx.bounds);
        match (phase, &mut self.held) {
            (Phase::Down, None) if ctx.bounds.contains(point) && self.land.is_some() => {
                self.held = Some(match button {
                    MouseButton::Left => {
                        let from = sight.place(point);
                        Held::Draws { from, begun: point, to: from }
                    }
                    MouseButton::Middle | MouseButton::Right => Held::Moves { last: point },
                    _ => return,
                });
                ctx.capture();
            }
            (Phase::Move, Some(Held::Draws { to, .. })) => *to = sight.place(point),
            (Phase::Move, Some(Held::Moves { last })) => {
                let by = point - std::mem::replace(last, point);
                self.sight = Some(FlatSight { origin: sight.origin + by, ..sight });
            }
            (Phase::Up, Some(Held::Draws { begun, to, .. })) => {
                *to = sight.place(point);
                let is_press = begun.distance(point) < STILL;
                let area = self.drawing().filter(|_| !is_press);
                if let Some(area) = area {
                    ctx.emit(Action::Custom(format!("{DRAWN}{},{},{},{}", area.x, area.y, area.width, area.height)));
                } else if let Some(at) = self.region_at(ctx.bounds, point) {
                    self.at = Some(at);
                    ctx.emit(Action::Selected(at));
                }
                self.let_go(ctx);
            }
            (Phase::Up | Phase::Cancel, Some(_)) => self.let_go(ctx),
            _ => return,
        }
        ctx.consume();
        ctx.redraw();
    }

    /// The nearest region in this direction, those that are straight ahead first.
    fn next(&self, way: Vec2) -> Option<usize> {
        let Some(at) = self.at.filter(|at| *at < self.regions.len()) else {
            return (!self.regions.is_empty()).then_some(0);
        };
        let from = self.regions[at].area.center();
        let cost = |to: usize| {
            let by = self.regions[to].area.center() - from;
            let ahead = by.dot(way);
            (ahead > 0.01).then(|| ahead + by.perp_dot(way).abs() * 3.0)
        };
        let costs = (0..self.regions.len()).filter_map(|to| Some((to, cost(to)?)));
        costs.min_by(|one, other| one.1.total_cmp(&other.1)).map(|(to, _)| to).or(Some(at))
    }

    fn go(&mut self, ctx: &mut EventCtx, way: Vec2) {
        self.at = self.next(way);
        // What the keyboard is on has to be in sight.
        if let (Some(at), Some(sight)) = (self.at, &mut self.sight) {
            let area = sight.area(self.regions[at].area);
            let low = Vec2::new(ctx.bounds.x - area.x, ctx.bounds.y - area.y).max(Vec2::ZERO);
            let high = Vec2::new(area.right() - ctx.bounds.right(), area.bottom() - ctx.bounds.bottom()).max(Vec2::ZERO);
            sight.origin += low - high;
        }
        ctx.redraw();
        ctx.consume();
    }
}

impl Widget for RegionMap {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        let sight = self.seen(bounds);
        let has_keyboard = ctx.focus_visible();
        ctx.canvas.clipped(bounds, |canvas| {
            for (at, region) in self.regions.iter().enumerate() {
                let area = sight.area(region.area);
                if !area.intersects(bounds) {
                    continue;
                }
                let side = area.width.min(area.height);
                let (gap, has_edges) = (if side >= GAPS_FROM { line::THIN * 0.5 } else { 0.0 }, side >= EDGES_FROM);
                let area = area.expand(-gap);
                canvas.fill_rect(area, if region.is_on { t.accent.with_alpha(OFF) } else { t.border });
                if region.is_on && has_edges {
                    canvas.stroke_rect(area, 0.0, line::THIN, t.accent);
                }
                if region.tone != Tone::Neutral {
                    // In the corner, so that it is told apart by more than its color.
                    let side = (area.width.min(area.height) * 0.4).min(space::INNER);
                    let end = Vec2::new(area.right(), area.y);
                    canvas.fill_triangle(end - Vec2::X * side, end, end + Vec2::Y * side, t.ink_of(region.tone));
                }
                if has_keyboard && self.at == Some(at) {
                    parts::ring(canvas, t, area, 0.0);
                }
            }
            if let Some(outline) = self.outline {
                canvas.stroke_rect(sight.area(outline), corner::FIELD, line::MARK, t.accent);
            }
            if let Some(eye) = self.eye {
                let at = sight.point(eye.at);
                if let Some(faces) = eye.faces.try_normalize() {
                    let side = faces.perp() * space::NEAR;
                    canvas.fill_triangle(at + faces * space::EDGE, at + side, at - side, t.ink().with_alpha(OFF));
                }
                canvas.circle(at, space::TIGHT, t.ink());
            }
            if let Some(drawing) = self.drawing() {
                let area = sight.area(drawing);
                canvas.fill_rect(area, t.chosen());
                canvas.stroke_rect(area, 0.0, line::THIN, t.accent);
                let says = format!("{:.0} × {:.0} m", drawing.width, drawing.height);
                let words = Rect::new(area.x + space::TIGHT, area.y + space::TIGHT, (bounds.right() - area.x).max(0.0), text::SMALL + space::TIGHT);
                parts::word(canvas, ctx.font, words, &says, text::SMALL, t.ink());
            }
        });
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        match &event.event {
            InputEvent::Pointer(pointer) => self.pointer(ctx, pointer.phase, pointer.button, pointer.position),
            InputEvent::Scroll(scroll) if ctx.bounds.contains(event.mouse) && self.land.is_some() => {
                let notches = scroll.pixels(ctx.bounds.size()).y / 40.0;
                self.zoom_at(ctx, event.mouse, NOTCH.powf(notches.clamp(-4.0, 4.0)));
                ctx.consume();
            }
            InputEvent::Magnify(by) if ctx.bounds.contains(event.mouse) && self.land.is_some() => {
                self.zoom_at(ctx, event.mouse, (1.0 + by).clamp(0.5, 2.0));
                ctx.consume();
            }
            InputEvent::Focus(false) if self.held.is_some() => self.let_go(ctx),
            InputEvent::Key { key: Key::Escape, down: true, .. } if self.held.is_some() => {
                self.let_go(ctx);
                ctx.consume();
            }
            InputEvent::Key { key, down: true, .. } if ctx.focused && !self.regions.is_empty() => match key {
                Key::Left => self.go(ctx, Vec2::NEG_X),
                Key::Right => self.go(ctx, Vec2::X),
                Key::Up => self.go(ctx, Vec2::NEG_Y),
                Key::Down => self.go(ctx, Vec2::Y),
                Key::PageUp => {
                    self.zoom_at(ctx, ctx.bounds.center(), NOTCH);
                    ctx.consume();
                }
                Key::PageDown => {
                    self.zoom_at(ctx, ctx.bounds.center(), 1.0 / NOTCH);
                    ctx.consume();
                }
                Key::Home => {
                    self.sight = None;
                    ctx.redraw();
                    ctx.consume();
                }
                Key::Enter | Key::Space => {
                    if let Some(at) = self.at {
                        ctx.emit(Action::Selected(at));
                    }
                    ctx.consume();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        match self.held {
            Some(Held::Moves { .. }) => Some(Cursor::Grabbing),
            _ => (self.land.is_some() && bounds.contains(point)).then_some(Cursor::Crosshair),
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        if self.held.is_some() || !bounds.contains(point) {
            return None;
        }
        let at = self.region_at(bounds, point)?;
        Some(self.regions[at].says.clone()).filter(|says| !says.is_empty())
    }

    /// Each region that can be seen, and whether it is used.
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let sight = self.seen(bounds);
        let regions = self.regions.iter().enumerate().filter_map(|(at, region)| {
            let area = sight.area(region.area).intersection(bounds)?;
            Some(AccessNode::new(Role::Cell, &region.says, area).checked(region.is_on).selected(self.at == Some(at)))
        });
        Some(AccessNode::new(Role::Table, "", bounds).with_children(regions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rect = Rect::new(10.0, 20.0, 428.0, 428.0);

    /// Four by four regions of 100 units, the first one at (-200, -200).
    fn map() -> RegionMap {
        let mut map = RegionMap::default();
        let region = |at: usize| Region {
            area: Rect::new((at % 4) as f32 * 100.0 - 200.0, (at / 4) as f32 * 100.0 - 200.0, 100.0, 100.0),
            says: format!("Cell {at}"),
            ..Region::default()
        };
        map.set_regions((0..16).map(region).collect());
        map
    }

    fn ctx() -> EventCtx {
        EventCtx::new(BOUNDS, BOUNDS, true, true, false, true, Font::default())
    }

    fn send(map: &mut RegionMap, events: &[InputEvent]) -> Vec<Action> {
        let mut said = Vec::new();
        for event in events {
            let mouse = if let InputEvent::Pointer(pointer) = event { pointer.position } else { BOUNDS.center() };
            let mut ctx = ctx();
            map.event(&mut ctx, &Event { time: 0.0, event: event.clone(), modifiers: Default::default(), mouse });
            said.extend(ctx.take_actions());
        }
        said
    }

    /// Where a place of the land is on the screen while all of it is in sight, at one pixel for each unit.
    fn at(x: f32, y: f32) -> Vec2 {
        BOUNDS.center() + Vec2::new(x, y)
    }

    #[test]
    fn a_rectangle_is_said_in_the_units_of_the_land() {
        let mut map = map();
        let left = |down, point| InputEvent::mouse(MouseButton::Left, down, point);
        let said = send(&mut map, &[left(true, at(150.0, 120.0)), InputEvent::moved(at(0.0, 0.0)), left(false, at(-50.0, -30.0))]);
        let [Action::Custom(said)] = &said[..] else { panic!("{said:?}") };
        let area = RegionMap::drawn(said).unwrap();
        assert!((area.x + 50.0).abs() < 0.01 && (area.y + 30.0).abs() < 0.01, "{area:?}");
        assert!((area.width - 200.0).abs() < 0.01 && (area.height - 150.0).abs() < 0.01, "{area:?}");
        assert_eq!([RegionMap::drawn("drawn:1,2,3"), RegionMap::drawn("drawn:1,2,3,NaN"), RegionMap::drawn("tab")], [None; 3]);
    }

    #[test]
    fn a_press_takes_the_region_below_it() {
        let mut map = map();
        let press = |down| InputEvent::mouse(MouseButton::Left, down, at(-150.0, -50.0));
        assert_eq!(send(&mut map, &[press(true), press(false)]), [Action::Selected(4)]);
        assert_eq!(map.tooltip_at(BOUNDS, at(-150.0, -50.0)).as_deref(), Some("Cell 4"));
        assert_eq!(map.tooltip_at(BOUNDS, at(-210.0, -50.0)), None);
    }

    #[test]
    fn what_is_below_the_pointer_stays_there_while_it_gets_larger() {
        let mut map = map();
        let point = at(120.0, 40.0);
        let place = map.seen(BOUNDS).place(point);
        (0..5).for_each(|_| map.zoom_at(&mut ctx(), point, NOTCH));
        assert!(map.seen(BOUNDS).place(point).distance(place) < 0.01);
        assert!(map.seen(BOUNDS).zoom > 2.0);
        // The same land keeps how it is seen, another one doesn't.
        let regions = map.regions().to_vec();
        map.set_regions(regions.clone().into());
        assert!(map.sight.is_some());
        map.set_regions(regions[..8].into());
        assert!(map.sight.is_none());
    }

    #[test]
    fn the_keyboard_goes_from_region_to_region() {
        let mut map = map();
        let press = |key| InputEvent::key(key, true);
        let keys = [Key::Right, Key::Right, Key::Down, Key::Left, Key::Left, Key::Enter];
        assert_eq!(send(&mut map, &keys.map(press)), [Action::Selected(4)], "the edge is the end");
    }
}
