//! A plan of a room with things to pull at (`tool-overlay`).
//!
//! `Plan` is a control of its own that uses the parts of `horizon_ui::overlay`, as an editor for a level or a layout does: handles
//! for what is chosen, a pull with its keys and a typed number, lines that hold what is pulled, and shapes that know what is under
//! the pointer.

use horizon::prelude::*;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};
use horizon_ui::accessibility::{AccessNode, Role};
use horizon_ui::overlay::{
    Clicks, FlatSight, Form, Handle, HandleForm, Handles, Knob, Line, Pull, PullStep, Shape, Shapes, Sight, Snap, Span, Tip, guide, note_beside, stepped,
};
use horizon_ui::prelude::*;
use horizon_ui::{Cursor, EventCtx, Paint, Theme};

use crate::{Control, GalleryScene};

/// The room in metres.
const ROOM: Rect = Rect::new(0.0, 0.0, 8.0, 5.0);
/// Everything lands on 10 centimetres, unless a neighbour is nearer.
const GRID: f32 = 0.1;
/// How near a line has to be to hold something, in pixels.
const HOLDS: f32 = 8.0;
/// How long the arrows are, in pixels.
const ARROW: f32 = 64.0;
/// Nothing gets smaller than this.
const LEAST: f32 = 0.2;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    /// The whole piece.
    Piece,
    /// Only along x or y.
    Along(usize),
    /// The corner to the right with the first bit, and below with the second one.
    Corner(usize),
}

struct Piece {
    name: &'static str,
    area: Rect,
}

struct Held {
    pull: Pull<Grip>,
    before: Rect,
    snap: Snap,
    /// The lines that hold it: across which axis, and from where to where in the room.
    guides: Vec<(usize, Vec3, Vec3)>,
}

struct Plan {
    pieces: Vec<Piece>,
    chosen: usize,
    clicks: Clicks,
    held: Option<Held>,
    under: Option<Grip>,
}

fn span(area: Rect) -> Span {
    (area.min().extend(0.0), area.max().extend(0.0))
}

fn sight(bounds: Rect) -> FlatSight {
    let zoom = ((bounds.size() - Vec2::splat(96.0)) / ROOM.size()).min_element().max(1.0);
    FlatSight { origin: bounds.center() - ROOM.size() * zoom * 0.5, zoom, is_up: false }
}

impl Plan {
    fn new() -> Self {
        let piece = |name, x, y, width, height| Piece { name, area: Rect::new(x, y, width, height) };
        let pieces = vec![
            piece("Carpet", 2.6, 1.4, 3.0, 2.2),
            piece("Sofa", 0.4, 1.6, 0.9, 2.0),
            piece("Table", 3.4, 2.0, 1.4, 0.8),
            piece("Shelf", 5.0, 0.0, 2.4, 0.4),
            piece("Plant", 7.2, 4.2, 0.5, 0.5),
        ];
        Self { pieces, chosen: 2, clicks: Clicks::default(), held: None, under: None }
    }

    fn shapes(&self, t: Option<&Theme>) -> Shapes {
        let mut shapes = Shapes::default();
        for (number, piece) in self.pieces.iter().enumerate() {
            let (low, high) = span(piece.area);
            let corners = vec![low, vec3(high.x, low.y, 0.0), high, vec3(low.x, high.y, 0.0)];
            let mut shape = Shape::new(Form::Area(corners)).of(number as u32);
            if let Some(t) = t {
                let ink = if number == self.chosen { t.accent } else { t.muted };
                shape = shape.filled(t.control()).lined(if number == self.chosen { 2.0 } else { 1.0 }, ink);
            }
            shapes.push(shape);
        }
        shapes
    }

    fn handles(&self, sight: FlatSight, inks: [Color; 3]) -> Handles<Grip> {
        let mut handles = Handles::default();
        let area = sight.area(self.pieces[self.chosen].area);
        for (axis, way, name) in [(0, Vec2::X, "Move along x"), (1, Vec2::Y, "Move along y")] {
            let points = vec![area.center(), area.center() + way * ARROW];
            let form = HandleForm::Line { points, tip: Tip::Arrow };
            handles.push(Handle { id: Grip::Along(axis), name: name.into(), form, ink: inks[axis], cursor: Cursor::Move });
        }
        for corner in 0..4 {
            let at = vec2(if corner & 1 == 0 { area.x } else { area.right() }, if corner & 2 == 0 { area.y } else { area.bottom() });
            let cursor = if corner == 0 || corner == 3 { Cursor::ResizeNwSe } else { Cursor::ResizeNeSw };
            let form = HandleForm::Knob { at, knob: Knob::Square, size: 4.0 };
            handles.push(Handle { id: Grip::Corner(corner), name: "Corner".into(), form, ink: inks[2], cursor });
        }
        handles
    }

    fn take(&mut self, grip: Grip, at: Vec2, event: &Event) {
        let others = self.pieces.iter().enumerate().filter(|(number, _)| *number != self.chosen);
        let before = self.pieces[self.chosen].area;
        let snap = Snap::new(span(before), others.map(|(_, piece)| span(piece.area)).collect()).within(1.0).inside(span(ROOM));
        let pull = Pull::new(grip, at, event.modifiers);
        let pull = if matches!(grip, Grip::Along(_)) { pull.with_numbers() } else { pull };
        self.held = Some(Held { pull, before, snap, guides: Vec::new() });
    }

    /// Puts what is held where the pointer, the lines around it and the keys want it.
    fn pull(&mut self, sight: FlatSight) {
        let Some(held) = &mut self.held else { return };
        let (from, to) = held.pull.way();
        let way = (sight.place(to) - sight.place(from)).extend(0.0);
        let is_free = held.pull.keys().is_free;
        let grid = (!is_free).then_some(GRID);
        let within = if is_free { 0.0 } else { HOLDS / sight.zoom };
        let (low, high) = span(held.before);
        let mut met = [None; 2];
        let mut area = held.before;
        held.guides.clear();
        match held.pull.held {
            Grip::Corner(corner) => {
                let mut ends = [low, high];
                for axis in 0..2 {
                    let side = corner >> axis & 1;
                    let line = [Line::Low, Line::High][side];
                    met[axis] = held.snap.meet(axis, &[line], way, within);
                    let at = ends[side][axis];
                    let at = met[axis].map_or_else(|| stepped(at + way[axis], grid), |meeting| meeting.at);
                    ends[side][axis] = if side == 0 { at.min(high[axis] - LEAST) } else { at.max(low[axis] + LEAST) };
                }
                area = Rect::from_corners(ends[0].truncate(), ends[1].truncate());
            }
            grip => {
                let mut by = Vec3::ZERO;
                for axis in (0..2).filter(|axis| grip == Grip::Piece || grip == Grip::Along(*axis)) {
                    (by[axis], met[axis]) = match held.pull.number() {
                        Some(number) => (number, None),
                        None => held.snap.settle(axis, way, low[axis], grid, within),
                    };
                }
                area = area.translate(by.truncate());
            }
        }
        let by = (area.min() - held.before.min()).extend(0.0);
        for axis in 0..2 {
            let line = met[axis].and_then(|meeting| held.snap.guide(axis, 1 - axis, &meeting, by));
            held.guides.extend(line.map(|(from, to)| (axis, from, to)));
        }
        self.pieces[self.chosen].area = area;
    }

    fn nudge(&mut self, key: Key) -> bool {
        let by = match key {
            Key::Left => Vec2::NEG_X,
            Key::Right => Vec2::X,
            Key::Up => Vec2::NEG_Y,
            Key::Down => Vec2::Y,
            Key::N => {
                self.chosen = (self.chosen + 1) % self.pieces.len();
                return true;
            }
            _ => return false,
        };
        let piece = &mut self.pieces[self.chosen];
        piece.area = piece.area.translate(by * GRID);
        true
    }
}

impl Widget for Plan {
    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        available
    }

    fn focusable(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        let handles = self.handles(sight(bounds), [Color::WHITE; 3]);
        let handle = match &self.held {
            Some(held) => handles.get(held.pull.held),
            None => handles.at(point),
        };
        handle.map(|handle| handle.cursor)
    }

    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let piece = &self.pieces[self.chosen];
        let where_it_is = format!("{} at {:.1} m, {:.1} m", piece.name, piece.area.x, piece.area.y);
        let handles = self.handles(sight(bounds), [Color::WHITE; 3]).access();
        Some(AccessNode::new(Role::Canvas, "Plan of a room", bounds).with_value(where_it_is).with_children(handles))
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, sight) = (ctx.theme, sight(ctx.bounds));
        ctx.canvas.fill_rect(ctx.bounds, t.field());
        ctx.canvas.stroke_rect(sight.area(ROOM), 0.0, 2.0, t.muted);
        self.shapes(Some(t)).paint(ctx.canvas, &sight);
        for piece in &self.pieces {
            let area = sight.area(piece.area);
            ctx.canvas.text(ctx.font, piece.name, area.min() + vec2(8.0, 6.0), 12.0, t.muted);
        }
        let lit = self.held.as_ref().map(|held| held.pull.held).or(self.under);
        self.handles(sight, [t.axis(0), t.axis(1), t.accent]).paint(ctx.canvas, t, lit);
        let Some(held) = self.held.as_ref().filter(|held| held.pull.is_on()) else { return };
        for (axis, from, to) in &held.guides {
            guide(ctx.canvas, t, *axis, sight.point(from.truncate()), sight.point(to.truncate()));
        }
        let area = self.pieces[self.chosen].area;
        let by = area.min() - held.before.min();
        let says = match (held.pull.held, held.pull.typed()) {
            (Grip::Corner(_), _) => format!("{:.2} × {:.2} m", area.width, area.height),
            (_, "") => format!("{:.2}, {:.2} m", by.x, by.y),
            (_, typed) => format!("{typed} m"),
        };
        note_beside(ctx.canvas, ctx.font, t, held.pull.way().1, &says, ctx.bounds);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let sight = sight(ctx.bounds);
        if let Some(step) = self.held.as_mut().and_then(|held| held.pull.event(event)) {
            match step {
                PullStep::Moved => self.pull(sight),
                PullStep::Clicked | PullStep::Dropped => self.held = None,
                PullStep::Cancelled => {
                    let before = self.held.take().map(|held| held.before);
                    self.pieces[self.chosen].area = before.unwrap_or(self.pieces[self.chosen].area);
                }
            }
            if self.held.is_none() {
                ctx.release();
            }
            ctx.consume();
            return ctx.redraw();
        }
        match &event.event {
            InputEvent::Pointer(p) if p.phase == Phase::Down && p.button == MouseButton::Left => {
                let mut grip = self.handles(sight, [Color::WHITE; 3]).at(p.position).map(|handle| handle.id);
                if grip.is_none() {
                    let under = self.shapes(None).under(&sight, p.position);
                    if let Some(number) = self.clicks.choose(p.position, under) {
                        self.chosen = number as usize;
                        grip = Some(Grip::Piece);
                    }
                }
                if let Some(grip) = grip {
                    self.take(grip, p.position, event);
                    ctx.capture();
                }
                ctx.focus();
            }
            InputEvent::Pointer(p) if p.phase == Phase::Move => {
                let under = self.handles(sight, [Color::WHITE; 3]).at(p.position).map(|handle| handle.id);
                if std::mem::replace(&mut self.under, under) == under {
                    return;
                }
            }
            InputEvent::Key { key, down: true, .. } if self.nudge(*key) => {}
            _ => return,
        }
        ctx.consume();
        ctx.redraw();
    }
}

pub struct ToolOverlay {
    ui: Ui,
    plan: WidgetId,
}

impl ToolOverlay {
    pub fn new() -> Self {
        let mut ui = Ui::new();
        let plan = ui.add(Plan::new());
        ui.set_focus(Some(plan));
        Self { ui, plan }
    }
}

impl GalleryScene for ToolOverlay {
    fn update(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32, _ui_cache: bool) {
        let room = ctx.viewport;
        let place = Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(24.0, 64.0),
            size: vec2(room.width - 48.0, (room.height - 136.0).max(160.0)),
            ..Style::default()
        };
        self.ui.set_style(self.plan, place);
        self.ui.update(ctx.input, room, dt);
        self.ui.drain_actions().for_each(drop);
        if self.ui.needs_redraw() {
            ctx.request_redraw();
        }
    }

    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, frame: &mut Frame, _ui_cache: bool) {
        self.ui.draw(&mut frame.ui_canvas, 1.0);
    }

    fn controls(&self) -> Vec<Control> {
        [
            ("Arrows and corners", "move and size what is chosen"),
            ("1.5 while pulling an arrow", "exactly that many metres"),
            ("Control", "off the grid and the lines"),
            ("Arrow keys, N", "10 cm, the next piece"),
        ]
        .into_iter()
        .map(|(input, action)| Control { input, action })
        .collect()
    }

    fn wants_redraw(&self) -> bool {
        self.ui.needs_redraw()
    }
}
