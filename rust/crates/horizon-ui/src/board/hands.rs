//! What the pointer and the keys do on a [`Board`].

use glam::Vec2;
use horizon_core::Rect;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase, Pointer};

use super::shape::{self, Guide, Grip, Keys};
use super::{Board, BoardEvent, BoardPart, FIT, IN, OUT, STEP, WHOLE, Zoom};
use crate::accessibility::{AccessNode, Role};
use crate::{Action, Cursor, EventCtx, Paint, Widget};
use horizon_graphics::Font;

/// How far the pointer goes with its button down before a press is a drag, in pixels.
const FAR: f32 = 4.0;
/// How near a line has to be to hold a part, in pixels.
const NEAR: f32 = 4.0;
/// Two presses within this time are a double click.
const DOUBLE: f64 = 0.4;
/// How much a notch of the wheel changes the size.
const WHEEL: f32 = 0.0025;
/// What a page of the wheel is.
const PAGE: Vec2 = Vec2::splat(400.0);

/// What is held.
#[derive(Clone, Debug)]
pub(super) enum Drag {
    /// The board itself, and how far it was from the middle.
    Board { from: Vec2, pan: Vec2 },
    Part(PartDrag),
    /// A rectangle that chooses all it goes over, in units of the board.
    Around { from: Vec2, to: Vec2, adds: bool, is_on: bool },
}

impl Drag {
    pub fn ids(&self) -> &[String] {
        match self {
            Self::Part(drag) => &drag.ids,
            _ => &[],
        }
    }
}

/// The chosen parts on the way to another place, or one that is pulled at.
#[derive(Clone, Debug)]
pub(super) struct PartDrag {
    /// Those that are moved. With one that is pulled at it is only this one.
    pub ids: Vec<String>,
    /// The one with the pointer on it.
    pub held: String,
    pub grip: Grip,
    pub start: Rect,
    pub now: Rect,
    /// What it is in, and what is beside it there.
    around: Rect,
    beside: Vec<Rect>,
    /// Where the pointer went down, on the board.
    from: Vec2,
    /// A press on a chosen part chooses it alone, but only when nothing was dragged.
    chooses: bool,
    pub is_on: bool,
    pub guides: Vec<Guide>,
    /// Why it doesn't move, said when somebody tries.
    refuses: String,
}

impl Board {
    fn say(&self, ctx: &mut EventCtx, event: BoardEvent) {
        self.link.say(event);
        ctx.emit(Action::Changed);
        ctx.redraw();
    }

    /// Chooses these from now on. The program is told, but the next press shouldn't have to wait for it.
    fn choose(&mut self, ctx: &mut EventCtx, ids: Vec<String>) {
        if ids != self.page.chosen {
            self.page.chosen.clone_from(&ids);
            self.say(ctx, BoardEvent::Chose(ids));
        }
    }

    /// What `held` is in, and what is beside it there.
    pub(super) fn neighbors(&self, held: &BoardPart, but: &[String]) -> (Rect, Vec<Rect>) {
        let around = held.within.as_deref().and_then(|within| self.part(within));
        let around = around.map_or(Rect::from_min_size(Vec2::ZERO, self.page.size), |part| part.area);
        let beside = self.page.parts.iter().filter(|part| {
            part.within == held.within && part.id != held.id && !part.is_hidden && !but.contains(&part.id)
        });
        (around, beside.map(|part| part.area).collect())
    }

    /// Those of `ids` that no other one of them takes along.
    fn outer(&self, ids: &[String]) -> Vec<String> {
        let is_outer = |id: &&String| self.part(id).is_some_and(|part| !self.around(part).any(|part| ids.contains(&part.id)));
        ids.iter().filter(is_outer).cloned().collect()
    }

    fn grab(&mut self, id: &str, grip: Grip, from: Vec2, chooses: bool) {
        let Some(part) = self.part(id) else {
            return;
        };
        let ids = if grip.is_whole() { self.outer(&self.page.chosen) } else { vec![part.id.clone()] };
        let refuses = if !self.page.rests.is_empty() {
            self.page.rests.clone()
        } else if grip.is_whole() {
            // One of several that stays doesn't keep the others from going. The program says which ones stayed.
            let stay = ids.iter().filter_map(|id| self.part(id)).map(|part| &part.stays);
            let is_free = stay.clone().any(String::is_empty);
            if is_free { String::new() } else { stay.last().cloned().unwrap_or_default() }
        } else {
            part.keeps_its_size.clone()
        };
        let (around, beside) = self.neighbors(part, &ids);
        self.drag = Some(Drag::Part(PartDrag {
            held: part.id.clone(),
            grip,
            start: part.area,
            now: part.area,
            around,
            beside,
            from,
            chooses,
            is_on: false,
            guides: Vec::new(),
            refuses,
            ids,
        }));
    }

    fn press(&mut self, ctx: &mut EventCtx, event: &Event, point: Vec2) {
        let sight = self.sight(ctx.bounds);
        let on_board = sight.on_board(point);
        let grip = self.grip_under(ctx.bounds, point);
        if let Some(id) = self.single().map(|part| part.id.clone()).filter(|_| !grip.is_whole()) {
            self.grab(&id, grip, on_board, false);
            return;
        }
        let adds = event.modifiers.shift || event.modifiers.primary();
        let Some(id) = self.part_at(on_board).map(|part| part.id.clone()) else {
            self.pressed = None;
            self.drag = Some(Drag::Around { from: on_board, to: on_board, adds, is_on: false });
            return;
        };
        if self.pressed.take().is_some_and(|(at, before)| before == id && event.time - at < DOUBLE) {
            self.say(ctx, BoardEvent::Opened(id));
            return;
        }
        self.pressed = Some((event.time, id.clone()));
        let is_chosen = self.page.chosen.contains(&id);
        if adds {
            let mut chosen = self.page.chosen.clone();
            chosen.retain(|chosen| *chosen != id);
            if !is_chosen {
                chosen.push(id);
            }
            self.choose(ctx, chosen);
            return;
        }
        // With one of several held, all of them go. Only a press that ends where it began means this one alone.
        if !is_chosen {
            self.choose(ctx, vec![id.clone()]);
        }
        self.grab(&id, Grip::WHOLE, on_board, is_chosen && self.page.chosen.len() > 1);
    }

    /// The edges of the chosen part at a point of the screen.
    pub(super) fn grip_under(&self, bounds: Rect, point: Vec2) -> Grip {
        let part = self.single().filter(|part| !part.is_locked && Self::room(bounds).contains(point));
        part.map_or(Grip::WHOLE, |part| shape::grip_at(self.sight(bounds).on_screen(part.area), point))
    }

    fn follow(&mut self, ctx: &mut EventCtx, point: Vec2) {
        let sight = self.sight(ctx.bounds);
        let on_board = sight.on_board(point);
        let far = FAR / sight.zoom;
        let (keys, grid, snaps) = (self.keys, self.page.grid, self.page.snaps);
        match &mut self.drag {
            Some(Drag::Board { from, pan }) => self.pan = *pan + (point - *from),
            Some(Drag::Around { from, to, is_on, .. }) => {
                *to = on_board;
                *is_on |= from.distance(on_board) >= far;
            }
            Some(Drag::Part(drag)) => {
                if !drag.is_on && drag.from.distance(on_board) < far {
                    return;
                }
                if !drag.refuses.is_empty() {
                    let why = std::mem::take(&mut drag.refuses);
                    self.drag = None;
                    self.say(ctx, BoardEvent::Refused(why));
                    return;
                }
                drag.is_on = true;
                drag.go(on_board - drag.from, keys, grid, snaps.then_some(NEAR / sight.zoom));
            }
            None => return,
        }
        ctx.redraw();
    }

    fn let_go(&mut self, ctx: &mut EventCtx) {
        ctx.release();
        ctx.redraw();
        match self.drag.take() {
            Some(Drag::Part(drag)) if drag.is_on => {
                if drag.now == drag.start {
                    return;
                }
                let event = if drag.grip.is_whole() {
                    let by = drag.now.min() - drag.start.min();
                    BoardEvent::Moved { ids: drag.ids, by }
                } else {
                    BoardEvent::Sized { id: drag.held, area: drag.now }
                };
                self.say(ctx, event);
            }
            Some(Drag::Part(drag)) if drag.chooses => self.choose(ctx, vec![drag.held]),
            Some(Drag::Around { from, to, adds, is_on }) => {
                let mut chosen = if adds { self.page.chosen.clone() } else { Vec::new() };
                if is_on {
                    let covered = Rect::from_corners(from, to);
                    let parts = self.page.parts.iter().filter(|part| {
                        let is_open = !part.is_hidden && !part.is_locked;
                        // Whatever lies behind the whole rectangle isn't what somebody draws it around.
                        is_open && part.area.intersects(covered) && !part.area.contains_rect(covered)
                    });
                    let ids: Vec<_> = parts.map(|part| part.id.clone()).collect();
                    chosen.extend(ids.into_iter().filter(|id| !self.page.chosen.contains(id) || !adds));
                }
                self.choose(ctx, chosen);
            }
            _ => {}
        }
    }

    fn pointer(&mut self, ctx: &mut EventCtx, event: &Event, pointer: &Pointer) {
        let point = pointer.position;
        let is_inside = Self::room(ctx.bounds).contains(point);
        match (pointer.phase, pointer.button) {
            // A ruler has nothing to press.
            (Phase::Down, _) if !is_inside => {}
            (Phase::Down, MouseButton::Left) => {
                ctx.capture();
                self.press(ctx, event, point);
            }
            (Phase::Down, MouseButton::Middle) => {
                ctx.capture();
                self.drag = Some(Drag::Board { from: point, pan: self.pan });
            }
            (Phase::Down, MouseButton::Right) => {
                // The menu is about what is under the pointer, or about all that is chosen when that is one of them.
                let under = self.part_at(self.sight(ctx.bounds).on_board(point)).map(|part| part.id.clone());
                if !under.as_ref().is_some_and(|under| self.page.chosen.contains(under)) {
                    self.choose(ctx, under.into_iter().collect());
                }
                return;
            }
            (Phase::Move, _) if self.drag.is_some() => self.follow(ctx, point),
            (Phase::Move, _) => {
                let over = self.part_at(self.sight(ctx.bounds).on_board(point)).filter(|_| is_inside);
                let over = over.map(|part| part.id.clone());
                let grip = self.grip_under(ctx.bounds, point);
                if (&over, grip) != (&self.over, self.grip) {
                    (self.over, self.grip) = (over, grip);
                    ctx.redraw();
                }
                return;
            }
            (Phase::Up, MouseButton::Left | MouseButton::Middle) => self.let_go(ctx),
            (Phase::Cancel, _) if self.drag.is_some() => {
                self.drag = None;
                ctx.release();
                ctx.redraw();
            }
            _ => return,
        }
        ctx.consume();
    }

    fn key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) {
        let shift = event.modifiers.shift;
        if event.modifiers.primary() || event.modifiers.alt {
            return;
        }
        let step = if shift { 10.0 } else { 1.0 };
        let by = match key {
            Key::Left => Vec2::new(-step, 0.0),
            Key::Right => Vec2::new(step, 0.0),
            Key::Up => Vec2::new(0.0, -step),
            Key::Down => Vec2::new(0.0, step),
            Key::Escape if self.drag.is_some() => {
                self.drag = None;
                ctx.release();
                ctx.redraw();
                ctx.consume();
                return;
            }
            Key::Escape if !self.page.chosen.is_empty() => {
                self.choose(ctx, Vec::new());
                ctx.consume();
                return;
            }
            Key::Enter | Key::KeypadEnter => {
                if let Some(id) = self.page.chosen.last().cloned() {
                    self.say(ctx, BoardEvent::Opened(id));
                    ctx.consume();
                }
                return;
            }
            _ => return,
        };
        let ids = self.outer(&self.page.chosen);
        let Some(last) = ids.last().and_then(|id| self.part(id)) else {
            return;
        };
        ctx.consume();
        let is_free = ids.iter().filter_map(|id| self.part(id)).any(|part| part.stays.is_empty());
        let event = if !self.page.rests.is_empty() {
            BoardEvent::Refused(self.page.rests.clone())
        } else if is_free {
            BoardEvent::Moved { ids, by }
        } else {
            BoardEvent::Refused(last.stays.clone())
        };
        self.say(ctx, event);
    }

    /// Gives the buttons of the size what happens, and says whether they took it.
    fn zoom_event(&mut self, ctx: &mut EventCtx, event: &Event) -> bool {
        let Some(area) = self.zoom_area(ctx.bounds, &ctx.font) else {
            return false;
        };
        let mut inner = ctx.nested(area);
        inner.focused = false;
        inner.hovered = area.contains(event.mouse);
        self.zooms.get_mut().event(&mut inner, event);
        let said = inner.take_actions();
        // A press beside a button is still on the plate and not on the board below it.
        let is_press = matches!(&event.event, InputEvent::Pointer(pointer) if pointer.phase == Phase::Down);
        let took = ctx.absorb(inner) || (is_press && area.contains(event.mouse));
        for action in said {
            let Action::Custom(id) = action else {
                continue;
            };
            let zoom = match &*id {
                OUT => Zoom::By(1.0 / STEP),
                IN => Zoom::By(STEP),
                WHOLE => Zoom::Whole,
                FIT => Zoom::Fit,
                _ => continue,
            };
            self.zoom_to(ctx.bounds, zoom);
            ctx.redraw();
        }
        if took {
            ctx.consume();
        }
        took
    }
}

impl PartDrag {
    /// Goes `by` from where it was at first. `near` is how near a line has to be to hold it, if lines hold it.
    fn go(&mut self, mut by: Vec2, keys: Keys, grid: Option<f32>, near: Option<f32>) {
        if self.grip.is_whole() && keys.keeps {
            by = if by.x.abs() >= by.y.abs() { Vec2::new(by.x, 0.0) } else { Vec2::new(0.0, by.y) };
        }
        let mut now = shape::sized(self.start, self.grip, by, keys);
        let mut is_held = [false; 2];
        self.guides.clear();
        if let Some(near) = near.filter(|_| !keys.is_free) {
            (now, self.guides, is_held) = shape::to_lines(now, self.grip, Some(self.around), &self.beside, near);
        }
        if let Some(grid) = grid.filter(|grid| *grid > 0.0 && !keys.is_free) {
            now = if self.grip.is_whole() {
                let step = shape::step_on_grid(now.min() - self.start.min(), grid, is_held);
                self.start.translate(step)
            } else {
                shape::size_on_grid(self.start, now, self.grip, grid, keys.from_middle, is_held)
            };
        }
        self.now = shape::on_tenths(now);
    }
}

fn cursor_of(grip: Grip) -> Option<Cursor> {
    Some(match (grip.is_wide(), grip.is_high()) {
        (true, true) if grip.falls() => Cursor::ResizeNwSe,
        (true, true) => Cursor::ResizeNeSw,
        (true, false) => Cursor::ResizeHorizontal,
        (false, true) => Cursor::ResizeVertical,
        _ => return None,
    })
}

impl Board {
    fn take(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.is_at(ctx.bounds);
        let keys = Keys {
            keeps: event.modifiers.shift,
            from_middle: event.modifiers.alt,
            is_free: event.modifiers.primary(),
        };
        if keys != self.keys {
            self.keys = keys;
            // A drag goes on from where the pointer is, and with Alt the distances come up.
            if matches!(self.drag, Some(Drag::Part(_))) {
                self.follow(ctx, event.mouse);
            }
            ctx.redraw();
        }
        if self.drag.is_none() && self.zoom_event(ctx, event) {
            return;
        }
        match &event.event {
            InputEvent::Pointer(pointer) => self.pointer(ctx, event, pointer),
            InputEvent::Key { key, down: true, .. } if ctx.focused || self.drag.is_some() => self.key(ctx, *key, event),
            InputEvent::Scroll(scroll) => {
                let by = scroll.pixels(PAGE);
                if event.modifiers.primary() {
                    // The size is chosen with the fingers and not by what they set going.
                    if !scroll.glides() {
                        self.zoom_at(ctx.bounds, event.mouse, (by.y * WHEEL).exp());
                    }
                } else if event.modifiers.shift {
                    self.pan.x += by.x + by.y;
                } else {
                    self.pan += by;
                }
                ctx.consume();
                ctx.redraw();
            }
            InputEvent::Magnify(by) => {
                self.zoom_at(ctx.bounds, event.mouse, by.exp());
                ctx.consume();
                ctx.redraw();
            }
            _ => {}
        }
    }
}

impl Widget for Board {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        self.draw(ctx);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        self.take(ctx, event);
        self.tell_look();
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let on_buttons = self.zoom_area(bounds, &Font::ui()).is_some_and(|area| area.contains(point));
        match &self.drag {
            Some(Drag::Board { .. }) => Some(Cursor::Grabbing),
            Some(Drag::Part(drag)) if drag.grip.is_whole() => drag.is_on.then_some(Cursor::Move),
            Some(Drag::Part(drag)) => cursor_of(drag.grip),
            Some(Drag::Around { .. }) => None,
            None if on_buttons => None,
            None => cursor_of(self.grip_under(bounds, point)),
        }
    }

    fn focusable(&self) -> bool {
        true
    }

    fn accepts_scroll(&self) -> bool {
        true
    }

    fn claims_middle_click(&self, _bounds: Rect, _point: Vec2) -> bool {
        true
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let area = self.zoom_area(bounds, &Font::ui()).filter(|area| area.contains(point))?;
        self.zooms.borrow().tooltip_at(area, point)
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let sight = self.sight(bounds);
        let parts = self.page.parts.iter().filter(|part| !part.is_hidden).map(|part| {
            let node = AccessNode::new(Role::ListBoxOption, &*part.id, sight.on_screen(part.area));
            let node = node.with_value(&*part.text).describing(&*part.kind);
            node.selected(self.page.chosen.contains(&part.id))
        });
        let node = AccessNode::new(Role::Canvas, "Canvas", bounds).with_children(parts);
        let mut zooms = self.zoom_area(bounds, &Font::ui()).and_then(|area| self.zooms.borrow().access_node(area));
        // The keys are for the parts.
        zooms.iter_mut().for_each(AccessNode::lose_focus);
        Some(node.with_children(zooms))
    }
}
