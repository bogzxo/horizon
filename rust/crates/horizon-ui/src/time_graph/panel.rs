//! The panel around a [`TimeGraph`]: a low head that says where the hand is, how often something happened and which values are
//! drawn, with arrows to the moment before and after, and the graph below it.

use std::cell::RefCell;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, Key, MouseButton, Phase};

use super::TimeGraph;
use crate::accessibility::{AccessNode, Role};
use crate::look::parts::{self, Face, Variant};
use crate::look::{Icon, Ink, State, corner, height, line, space, text};
use crate::theme::Tone;
use crate::{Action, Cursor, EventCtx, Paint, Widget};

/// A value that is drawn, as the head shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimePin {
    pub name: String,
    /// What it is now, for one that is no number and has no line.
    pub says: String,
    pub ink: Ink,
}

/// What the head says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TimeFace {
    pub title: String,
    /// Where the hand is and more about that. What there is no room for is left out, the last words first.
    pub says: Vec<(String, Tone)>,
    /// They leave at least half of the head to what it says.
    pub pins: Vec<TimePin>,
    /// What happened how often, such as "breakpoints 2".
    pub counts: Vec<String>,
    /// What the arrows lead to, such as "tick".
    pub step: String,
    /// How the panel comes back, for the tooltip of its cross.
    pub comes_back: String,
}

/// What somebody wants of the panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimeAsk {
    /// To another moment. While the hand is dragged there are many.
    Go(f64),
    /// A value out of the graph, by its number.
    Unpin(usize),
    Close,
}

/// What a [`TimePanel`] shows and does.
pub trait TimeModel: 'static {
    fn graph(&self) -> &TimeGraph;

    fn graph_mut(&mut self) -> &mut TimeGraph;

    /// What the head says while the hand is where the graph has it.
    fn face(&self) -> TimeFace;

    /// Whether there is another moment to go to now.
    fn can_go(&self) -> bool;

    fn asked(&mut self, what: TimeAsk);
}

/// A part of the head that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Pin(usize),
    Before,
    After,
    Close,
}

/// What is at the right end of the head.
struct Right {
    /// From the left.
    parts: Vec<(Part, Rect)>,
    /// Where the words for what happened end.
    counts: f32,
    /// Where the room for the words at the left ends.
    free: f32,
}

/// A [`TimeModel`] as a widget. Whatever the model can do can be done with the panel.
pub struct TimePanel<M: TimeModel> {
    model: M,
    /// What the head says, with the moment that it says it of.
    face: RefCell<Option<(f64, Rc<TimeFace>)>>,
    pointer: Option<Vec2>,
    /// The part of the head that has the keyboard, else the graph has it.
    at: Option<Part>,
}

impl<M: TimeModel + Default> Default for TimePanel<M> {
    fn default() -> Self {
        Self::of(M::default())
    }
}

impl<M: TimeModel + Default> TimePanel<M> {
    pub fn new() -> Self {
        Self::default()
    }
}

impl<M: TimeModel> Deref for TimePanel<M> {
    type Target = M;

    fn deref(&self) -> &M {
        &self.model
    }
}

impl<M: TimeModel> DerefMut for TimePanel<M> {
    fn deref_mut(&mut self) -> &mut M {
        self.face.take();
        &mut self.model
    }
}

impl<M: TimeModel> TimePanel<M> {
    pub const fn of(model: M) -> Self {
        Self {
            model,
            face: RefCell::new(None),
            pointer: None,
            at: None,
        }
    }

    /// How high it is.
    pub fn whole(&self) -> f32 {
        height::STRIP + self.graph().whole() + space::INNER
    }

    /// Whether the hand is dragged.
    pub fn is_held(&self) -> bool {
        self.graph().is_held()
    }

    fn face(&self) -> Rc<TimeFace> {
        let at = self.graph().at();
        let mut face = self.face.borrow_mut();
        if let Some((of, face)) = &*face
            && *of == at
        {
            return Rc::clone(face);
        }
        let new = Rc::new(self.model.face());
        *face = Some((at, Rc::clone(&new)));
        new
    }

    fn head(bounds: Rect) -> Rect {
        Rect::new(
            bounds.x + space::EDGE,
            bounds.y,
            (bounds.width - space::EDGE * 2.0).max(0.0),
            height::STRIP,
        )
    }

    fn plot(&self, bounds: Rect) -> Rect {
        let head = Self::head(bounds);
        let left = (bounds.bottom() - head.bottom()).max(0.0);
        let high = self.graph().whole().min(left);
        Rect::new(head.x, head.bottom(), head.width, high)
    }

    fn right(&self, bounds: Rect) -> Right {
        let (face, font) = (self.face(), Font::ui());
        let mut head = Self::head(bounds);
        head.width += space::NEAR;
        let mut parts = Vec::new();
        let y = head.center().y - height::BUTTON * 0.5;
        for part in [Part::Close, Part::After, Part::Before] {
            head.width -= height::BUTTON;
            parts.push((
                part,
                Rect::new(head.right(), y, height::BUTTON, height::BUTTON),
            ));
        }
        let counts = head.right() - space::GAP;
        let mut right = counts;
        for says in face.counts.iter().rev() {
            right -= font.measure(says, text::SIDE).x + space::EDGE;
        }
        for (index, pin) in face.pins.iter().enumerate().rev() {
            let wide = font.measure(&pin.name, text::SIDE).x
                + font.measure(&after_name(pin), text::SIDE).x;
            if right - wide < head.center().x {
                break;
            }
            right -= wide;
            parts.push((
                Part::Pin(index),
                Rect::new(right, head.y, wide, head.height),
            ));
            right -= space::EDGE;
        }
        parts.reverse();
        Right {
            parts,
            counts,
            free: right,
        }
    }

    /// What a part of the head does, in the words of its tooltip.
    fn does(face: &TimeFace, part: Part) -> Option<String> {
        Some(match part {
            Part::Pin(index) => format!("Take {} out of the graph", face.pins.get(index)?.name),
            Part::Before => format!("Previous {}", face.step),
            Part::After => format!("Next {}", face.step),
            Part::Close => format!("Close. {}", face.comes_back),
        })
    }

    fn part_at(&self, bounds: Rect, point: Vec2) -> Option<Part> {
        let mut parts = self.right(bounds).parts.into_iter();
        parts
            .find(|(_, area)| area.contains(point))
            .map(|(part, _)| part)
    }

    fn can(&self, part: Part) -> bool {
        match part {
            Part::Before => self.can_go() && self.graph().next(false).is_some(),
            Part::After => self.can_go() && self.graph().next(true).is_some(),
            Part::Pin(_) | Part::Close => true,
        }
    }

    fn press(&mut self, part: Part) {
        let asked = match part {
            Part::Before | Part::After if self.can(part) => {
                self.graph().next(part == Part::After).map(TimeAsk::Go)
            }
            Part::Before | Part::After => None,
            Part::Pin(index) => Some(TimeAsk::Unpin(index)),
            Part::Close => Some(TimeAsk::Close),
        };
        if let Some(asked) = asked {
            (**self).asked(asked);
        }
    }

    /// Tab goes from the graph through what is in the head, and out behind that.
    fn step(&mut self, bounds: Rect, is_back: bool) -> bool {
        let parts = self.right(bounds).parts;
        let can: Vec<Part> = parts
            .into_iter()
            .map(|(part, _)| part)
            .filter(|part| self.can(*part))
            .collect();
        let at = self
            .at
            .and_then(|at| can.iter().position(|part| *part == at));
        let next = match (at, is_back) {
            (None, true) => return false,
            (None, false) => can.first(),
            (Some(0), true) => None,
            (Some(at), true) => can.get(at - 1),
            (Some(at), false) if at + 1 == can.len() => return false,
            (Some(at), false) => can.get(at + 1),
        };
        self.at = next.copied();
        true
    }

    /// The keys of the head. False for one that the graph may have.
    fn takes_key(&mut self, ctx: &mut EventCtx, key: Key, event: &Event) -> bool {
        match (key, self.at) {
            (Key::Tab, _) if !event.modifiers.primary() && !event.modifiers.alt => {
                self.step(ctx.bounds, event.modifiers.shift)
            }
            (Key::Enter | Key::KeypadEnter | Key::Space, Some(part)) => {
                self.press(part);
                // The part may be gone with that, or lead nowhere any more.
                let parts = self.right(ctx.bounds).parts;
                let is_there = parts.iter().any(|(other, _)| *other == part);
                self.at = Some(part).filter(|part| is_there && self.can(*part));
                true
            }
            (Key::Escape, Some(_)) => {
                self.at = None;
                true
            }
            _ => false,
        }
    }

    fn paint_part(&self, ctx: &mut Paint<'_>, face: &TimeFace, part: Part, area: Rect) {
        let t = ctx.theme;
        let is_over = ctx.hovered && self.pointer.is_some_and(|point| area.contains(point));
        let icon = match part {
            Part::Before => Icon::ARROW_LEFT,
            Part::After => Icon::ARROW_RIGHT,
            Part::Close => Icon::CLOSE,
            Part::Pin(index) => {
                let pin = &face.pins[index];
                let ink = t.ink_by(pin.ink);
                let end = parts::word(ctx.canvas, ctx.font, area, &pin.name, text::SIDE, ink);
                let rest = Rect::new(end, area.y, area.right() - end + 1.0, area.height);
                let ink = if is_over { t.ink() } else { t.quiet() };
                let says = after_name(pin);
                parts::word(ctx.canvas, ctx.font, rest, &says, text::SIDE, ink);
                return;
            }
        };
        let state = State::over(is_over).unless_off(!self.can(part));
        parts::button(
            ctx.canvas,
            ctx.font,
            t,
            area,
            Face::icon(icon),
            Variant::Ghost,
            state,
        );
    }

    /// The title and what is said behind it, as far as there is room up to `free`.
    fn paint_says(&self, ctx: &mut Paint<'_>, face: &TimeFace, head: Rect, free: f32) {
        let t = ctx.theme;
        let room = |x: f32| Rect::new(x, head.y, (free - x).max(0.0), head.height);
        let title = room(head.x);
        let mut x = parts::word(
            ctx.canvas,
            parts::bold(),
            title,
            &face.title,
            text::NAME,
            t.ink(),
        );
        for (says, tone) in &face.says {
            x += space::EDGE;
            if says.is_empty() || x + ctx.font.measure(says, text::SIDE).x > free {
                break;
            }
            let ink = t.ink_of(*tone);
            x = parts::word(ctx.canvas, ctx.font, room(x), says, text::SIDE, ink);
        }
    }
}

/// What stands behind the name of a value.
fn after_name(pin: &TimePin) -> String {
    if pin.says.is_empty() {
        " pinned".to_owned()
    } else {
        format!(" {}", pin.says)
    }
}

impl<M: TimeModel> Widget for TimePanel<M> {
    fn access_node(&self, bounds: Rect) -> Option<AccessNode> {
        let face = self.face();
        let says = face.says.iter().map(|(says, _)| says).chain(&face.counts);
        let says: Vec<_> = says.filter(|says| !says.is_empty()).cloned().collect();
        let head = AccessNode::new(Role::Heading, &*face.title, Self::head(bounds));
        let parts = self.right(bounds).parts.into_iter();
        let parts = parts.filter_map(|(part, area)| {
            let does = Self::does(&face, part)?;
            let node = match part {
                Part::Pin(index) => {
                    let pin = &face.pins[index];
                    let name = format!("{}{}", pin.name, after_name(pin));
                    AccessNode::new(Role::Button, name, area).describing(does)
                }
                _ => AccessNode::new(Role::Button, does, area),
            };
            Some(
                node.disabled(!self.can(part))
                    .selected(self.at == Some(part)),
            )
        });
        Some(
            AccessNode::new(Role::Group, &*face.title, bounds)
                .with_children([head.describing(says.join(", "))])
                .with_children(parts)
                .with_children(self.graph().access_node(self.plot(bounds))),
        )
    }

    fn measure(&self, _font: &Font, available: Vec2) -> Vec2 {
        Vec2::new(available.x, self.whole())
    }

    fn focusable(&self) -> bool {
        self.can_go()
    }

    /// What is beside it keeps the keyboard when somebody drags the hand.
    fn leaves_focus(&self) -> bool {
        true
    }

    fn focus_entered(&mut self, reverse: bool) {
        self.at = reverse.then_some(Part::Close);
    }

    fn wants_tab(&self) -> bool {
        true
    }

    fn cursor(&self, bounds: Rect, point: Vec2) -> Option<Cursor> {
        if let Some(part) = self.part_at(bounds, point) {
            return self.can(part).then_some(Cursor::Pointer);
        }
        let cursor = self.graph().cursor(self.plot(bounds), point);
        cursor.filter(|_| self.can_go())
    }

    fn tooltip_at(&self, bounds: Rect, point: Vec2) -> Option<String> {
        let Some(part) = self.part_at(bounds, point) else {
            return self.graph().tooltip_at(self.plot(bounds), point);
        };
        Self::does(&self.face(), part)
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        let (t, bounds) = (ctx.theme, ctx.bounds);
        let (face, font) = (self.face(), Font::ui());
        ctx.canvas.fill_rect(bounds, t.bar());
        let edge = Rect::new(bounds.x, bounds.y, bounds.width, line::THIN);
        ctx.canvas.fill_rect(edge, t.line());
        let head = Self::head(bounds);
        let right = self.right(bounds);
        let mut inner = Paint {
            canvas: &mut *ctx.canvas,
            font: &font,
            ..*ctx
        };
        for &(part, area) in &right.parts {
            self.paint_part(&mut inner, &face, part, area);
            if inner.focused && self.at == Some(part) {
                parts::ring(inner.canvas, t, area, t.radius(corner::BUTTON));
            }
        }
        let mut end = right.counts;
        for says in face.counts.iter().rev() {
            let room = Rect::new(head.x, head.y, end - head.x, head.height);
            let from = parts::word_at_end(inner.canvas, &font, room, says, text::SIDE, t.quiet());
            end = from - space::EDGE;
        }
        self.paint_says(&mut inner, &face, head, right.free);
        inner.bounds = self.plot(bounds);
        inner.focused &= self.at.is_none();
        self.graph().paint(&mut inner);
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        let bounds = ctx.bounds;
        match &event.event {
            InputEvent::MouseMotion(point) => {
                let under = |at: Option<Vec2>| at.and_then(|at| self.part_at(bounds, at));
                if under(self.pointer) != under(Some(*point)) {
                    ctx.redraw();
                }
                self.pointer = Some(*point);
            }
            InputEvent::Pointer(pointer)
                if pointer.phase == Phase::Down && pointer.button == MouseButton::Left =>
            {
                if let Some(part) = self.part_at(bounds, pointer.position) {
                    self.press(part);
                    ctx.consume();
                    ctx.redraw();
                    return;
                }
                if !self.can_go() || !self.plot(bounds).contains(pointer.position) {
                    return;
                }
            }
            InputEvent::Key {
                key, down: true, ..
            } if ctx.focused && self.takes_key(ctx, *key, event) => {
                ctx.consume();
                ctx.redraw();
                return;
            }
            InputEvent::Key { .. } if !self.can_go() || self.at.is_some() => return,
            _ => {}
        }
        let mut child = ctx.nested(self.plot(bounds));
        self.model.graph_mut().event(&mut child, event);
        let went = child.take_actions().contains(&Action::Changed);
        ctx.absorb(child);
        if went && self.can_go() {
            // The program follows the hand while it is dragged.
            let to = self.graph().at();
            (**self).asked(TimeAsk::Go(to));
        }
    }
}

#[cfg(test)]
mod tests {
    use horizon_graphics::Canvas;
    use horizon_input::InputState;
    use horizon_layout::{Fill, Style};

    use super::*;
    use crate::Ui;

    struct Run {
        graph: TimeGraph,
        pins: Vec<String>,
        asked: Vec<TimeAsk>,
    }

    impl TimeModel for Run {
        fn graph(&self) -> &TimeGraph {
            &self.graph
        }

        fn graph_mut(&mut self) -> &mut TimeGraph {
            &mut self.graph
        }

        fn face(&self) -> TimeFace {
            let pin = |name: &String| TimePin {
                name: name.clone(),
                ..TimePin::default()
            };
            TimeFace {
                title: "Time Travel".to_owned(),
                says: vec![(format!("tick {}", self.graph.at()), Tone::Neutral)],
                pins: self.pins.iter().map(pin).collect(),
                counts: vec!["breakpoints 2".to_owned()],
                step: "tick".to_owned(),
                comes_back: "Run > Time Travel shows it again.".to_owned(),
            }
        }

        fn can_go(&self) -> bool {
            true
        }

        fn asked(&mut self, what: TimeAsk) {
            match what {
                TimeAsk::Go(at) => self.graph.set_time(0.0, 600.0, at),
                TimeAsk::Unpin(index) => {
                    self.pins.remove(index);
                }
                TimeAsk::Close => {}
            }
            self.asked.push(what);
        }
    }

    fn run() -> TimePanel<Run> {
        let mut graph = TimeGraph::new("tick", 60.0);
        graph.set_time(0.0, 600.0, 300.0);
        TimePanel::of(Run {
            graph,
            pins: vec!["vy".to_owned(), "state".to_owned()],
            asked: Vec::new(),
        })
    }

    #[test]
    fn the_parts_of_the_head_stand_beside_each_other_and_pins_give_way_first() {
        let panel = run();
        let wide = Rect::new(0.0, 0.0, 1400.0, panel.whole());
        let right = panel.right(wide);
        let parts: Vec<Part> = right.parts.iter().map(|(part, _)| *part).collect();
        let all = [
            Part::Pin(0),
            Part::Pin(1),
            Part::Before,
            Part::After,
            Part::Close,
        ];
        assert_eq!(parts, all);
        let areas = right.parts.iter().map(|(_, area)| area);
        assert!(
            areas
                .clone()
                .zip(areas.skip(1))
                .all(|(a, b)| a.right() <= b.x)
        );
        assert!(right.counts < right.parts[2].1.x && right.free < right.parts[0].1.x);
        let narrow = Rect::new(0.0, 0.0, 420.0, panel.whole());
        assert!(panel.right(narrow).parts.len() < all.len());
    }

    #[test]
    fn the_head_and_the_hand_say_what_they_are_to_somebody_who_doesnt_see_them() {
        let panel = run();
        let bounds = Rect::new(0.0, 0.0, 1400.0, panel.whole());
        let said = panel.access_node(bounds).expect("a node");
        assert!(said.nameless().is_empty(), "{:?}", said.nameless());
        let head = said.find(Role::Heading, "Time Travel").expect("the head");
        assert_eq!(head.description, "tick 300, breakpoints 2");
        let pin = said.find(Role::Button, "vy pinned").expect("a pin");
        assert_eq!(pin.description, "Take vy out of the graph");
        assert!(said.find(Role::Button, "Next tick").is_some());
        let hand = said.find(Role::Slider, "Time").expect("the graph");
        assert_eq!(hand.value, "tick 300, 5.0 s");
    }

    #[test]
    fn everything_in_the_head_can_be_reached_with_the_keyboard() {
        let mut ui = Ui::new();
        let id = ui.add(run());
        ui.set_style(
            id,
            Style {
                fill: Fill::Both,
                ..Style::default()
            },
        );
        ui.set_focus(Some(id));
        let mut input = InputState::default();
        let mut key = |ui: &mut Ui, key: Key| {
            for down in [true, false] {
                input.push(InputEvent::key(key, down));
                ui.update(&input, Rect::new(0.0, 0.0, 1400.0, 200.0), 0.016);
                input.end_frame();
                ui.draw(&mut Canvas::new(), 1.0);
            }
            let panel = ui.get_mut::<TimePanel<Run>>(id).expect("the panel");
            std::mem::take(&mut panel.asked)
        };
        assert_eq!(key(&mut ui, Key::Tab), []);
        assert_eq!(key(&mut ui, Key::Enter), [TimeAsk::Unpin(0)]);
        // The next one is in its place now.
        assert_eq!(key(&mut ui, Key::Enter), [TimeAsk::Unpin(0)]);
        key(&mut ui, Key::Tab);
        assert!(matches!(key(&mut ui, Key::Enter)[..], [TimeAsk::Go(at)] if at < 300.0));
        key(&mut ui, Key::Tab);
        key(&mut ui, Key::Tab);
        assert_eq!(key(&mut ui, Key::Enter), [TimeAsk::Close]);
        key(&mut ui, Key::Escape);
        assert!(
            matches!(key(&mut ui, Key::Left)[..], [TimeAsk::Go(_)]),
            "the graph has it again"
        );
    }
}
