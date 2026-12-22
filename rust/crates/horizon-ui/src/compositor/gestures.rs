//! Finger gestures, turned into the events a [`Ui`](crate::Ui) already understands.
//!
//! The compositor follows one contact at a time, the first that went down while nothing else was held; the
//! others are left to the game. A finger is a mouse that only hovers while it is down, but it cannot say up front
//! whether it is tapping, dragging or scrolling, so a press inside something that scrolls waits to find out:
//!
//! - it goes past the touch slop mostly up or down and it is a scroll, sent as [`Scroll`] events in pixels with the
//!   phases of a trackpad (so the elastic ends of a scroll panel work), and let go of mid swipe it flings on;
//! - it is let go of first and it was a tap, the press and the release arrive together;
//! - it holds still for the long-press time and it is what a right click would be;
//! - it goes past the slop mostly sideways and the press was meant for what it is on, delivered where it began.

use super::{ModuleId, WidgetId};
use glam::Vec2;
use horizon_input::{
    Event, InputEvent, InputState, Modifiers, MouseButton, Phase, Pointer, PointerKind, Scroll,
    ScrollPhase, ScrollUnit,
};

/// What the gestures are tuned by, in screen pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settings {
    /// How far a finger goes before a press is a drag.
    pub slop: f32,
    /// How long a finger holds still for a right click.
    pub long_press: f32,
    /// How quickly a fling slows down, a share of its speed every second.
    pub friction: f32,
}

/// The slowest a fling still goes on at, in pixels a second.
const MIN_FLING: f32 = 40.0;
/// How long a finger can rest at the end of a swipe before the swipe is no fling.
const FLING_IDLE: f64 = 0.1;
#[derive(Clone, Copy, Debug)]
struct Touch {
    id: u64,
    start: Vec2,
    last: Vec2,
    /// When the finger last moved, in the events' time.
    last_move: f64,
    held_for: f32,
    velocity: Vec2,
    moved: bool,
    long_pressed: bool,
    /// A long press took the gesture, nothing else of it is delivered.
    consumed: bool,
    panning: bool,
    /// The press is held back until it is clear what the finger is doing.
    deferred: bool,
    can_pan: bool,
    /// The widgets have been given the press (and so must be told if it is cancelled).
    delivered: bool,
}

/// The state of the touch gestures of a compositor.
#[derive(Debug, Default)]
pub(super) struct Gestures {
    touch: Option<Touch>,
    fling: Option<Vec2>,
    /// How many mouse buttons are down, a finger never takes over a mouse that is pressing.
    buttons_down: u32,
    /// The pan and its momentum stay on the original scroll chain.
    pan_origin: Vec2,
    pan_from: Option<(ModuleId, WidgetId)>,
    pub(super) pan_route: Option<(ModuleId, WidgetId)>,
    context: Option<Event>,
    /// After a finger lifts the pointer stays where it was but is no longer hovering anything.
    hidden: bool,
    /// Where a finger that had held long enough was lifted from, until it is taken.
    lifted_held: Option<Vec2>,
    time: f64,
    modifiers: Modifiers,
}

impl Gestures {
    /// Whether anything about the gestures needs another frame without any input arriving.
    pub fn active(&self) -> bool {
        self.fling.is_some() || self.touch.is_some_and(|t| !t.moved && !t.consumed)
    }

    /// Whether a finger is scrolling something right now, rather than pressing what it went down on.
    pub fn is_touch_panning(&self) -> bool {
        self.touch.is_some_and(|t| t.panning)
    }

    /// Whether the pointer is a finger that is up, and so over nothing.
    pub fn pointer_hidden(&self) -> bool {
        self.hidden
    }

    /// Where a finger that held still for the long-press time was lifted from (where it went down), once.
    pub fn take_lifted_hold(&mut self) -> Option<Vec2> {
        self.lifted_held.take()
    }

    /// Drops every gesture, as when the window loses the focus.
    pub fn cancel_all(&mut self) {
        self.touch = None;
        self.context = None;
        self.pan_from = None;
        self.pan_route = None;
        self.fling = None;
    }

    pub fn take_context(&mut self) -> Option<Event> {
        self.context.take()
    }

    pub fn consume_hold(&mut self, show_tooltip: bool) {
        if let Some(t) = self.touch.as_mut() {
            t.consumed = true;
            t.long_pressed = show_tooltip;
            t.deferred = false;
        }
    }

    fn event(&self, event: InputEvent, at: Vec2) -> Event {
        Event {
            time: self.time,
            event,
            modifiers: self.modifiers,
            mouse: at,
        }
    }

    fn scroll(&mut self, delta: Vec2, phase: ScrollPhase, at: Vec2) -> Event {
        if phase != ScrollPhase::None {
            self.pan_route = self.pan_from;
        }
        self.event(
            InputEvent::Scroll(Scroll {
                delta,
                unit: ScrollUnit::Pixels,
                phase,
            }),
            at,
        )
    }

    fn touch_pointer(&self, phase: Phase, id: u64, at: Vec2, button: MouseButton) -> Event {
        let pressure = if phase == Phase::Up { 0.0 } else { 1.0 };
        let pointer = Pointer {
            button,
            ..Pointer::touch(id, phase, at, pressure)
        };
        self.event(InputEvent::Pointer(pointer), at)
    }

    /// Turns the events of one frame (and the time that has gone by) into the ones the modules see.
    pub fn process(
        &mut self,
        source: &InputState,
        dt: f32,
        settings: Settings,
        scrolls_at: &dyn Fn(Vec2) -> bool,
        target_at: &dyn Fn(Vec2) -> Option<(ModuleId, WidgetId, bool)>,
    ) -> Vec<Event> {
        self.pan_route = None;
        let mut out = Vec::with_capacity(source.events().len());
        self.time += f64::from(dt.max(0.0));
        for e in source.events() {
            self.time = self.time.max(e.time);
            self.modifiers = e.modifiers;
            match &e.event {
                InputEvent::Pointer(p) if p.kind == PointerKind::Touch => {
                    self.touch_event(e, p, &settings, scrolls_at, target_at, &mut out);
                }
                InputEvent::Pointer(p) => {
                    self.hidden = false;
                    match p.phase {
                        Phase::Down => self.buttons_down += 1,
                        Phase::Up => self.buttons_down = self.buttons_down.saturating_sub(1),
                        Phase::Cancel => self.buttons_down = 0,
                        Phase::Move => {}
                    }
                    out.push(e.clone());
                }
                InputEvent::Focus(false) => {
                    self.cancel_all();
                    self.buttons_down = 0;
                    out.push(e.clone());
                }
                _ => out.push(e.clone()),
            }
        }
        self.step(dt, &settings, &mut out);
        out
    }

    // ---- fingers --------------------------------------------------------------------------------

    fn forward(e: &Event, p: &Pointer) -> Event {
        Event {
            mouse: p.position,
            ..e.clone()
        }
    }

    fn touch_event(
        &mut self,
        e: &Event,
        p: &Pointer,
        settings: &Settings,
        scrolls_at: &dyn Fn(Vec2) -> bool,
        target_at: &dyn Fn(Vec2) -> Option<(ModuleId, WidgetId, bool)>,
        out: &mut Vec<Event>,
    ) {
        match p.phase {
            Phase::Down => {
                // Only the first finger is followed, and not while a mouse button is held
                if self.touch.is_some() || self.buttons_down > 0 {
                    return;
                }
                self.fling = None;
                self.hidden = false;
                self.pan_origin = p.position;
                let can_pan = scrolls_at(p.position);
                let target = target_at(p.position);
                self.pan_from = target.map(|(m, w, _)| (m, w));
                let deferred = can_pan || target.is_some_and(|(_, _, text)| text);
                self.touch = Some(Touch {
                    id: p.id,
                    start: p.position,
                    last: p.position,
                    last_move: e.time,
                    held_for: 0.0,
                    velocity: Vec2::ZERO,
                    moved: false,
                    long_pressed: false,
                    consumed: false,
                    panning: false,
                    deferred,
                    can_pan,
                    delivered: !deferred,
                });
                if !deferred {
                    out.push(Self::forward(e, p));
                }
            }
            Phase::Move => {
                let Some(mut t) = self.touch.filter(|t| t.id == p.id) else {
                    return;
                };
                let since = (e.time - t.last_move).max(0.0) as f32;
                if t.consumed {
                    self.touch = Some(t);
                    return;
                }
                if t.panning {
                    let delta = p.position - t.last;
                    t.last = p.position;
                    t.last_move = e.time;
                    if since > 0.0 {
                        t.velocity = t.velocity.lerp(delta / since, 0.5);
                    }
                    if delta != Vec2::ZERO {
                        out.push(self.scroll(delta, ScrollPhase::Touching, t.start));
                    }
                    self.touch = Some(t);
                    return;
                }
                let moved = p.position - t.start;
                if !t.moved && moved.length() > settings.slop {
                    t.moved = true;
                    t.last = p.position;
                    t.last_move = e.time;
                    // Mostly up or down on something that scrolls is a scroll, anything else the
                    // press it was all along
                    if t.deferred && t.can_pan && moved.y.abs() >= moved.x.abs() {
                        t.panning = true;
                        t.deferred = false;
                        t.velocity = Vec2::ZERO;
                        out.push(self.scroll(moved, ScrollPhase::Touching, t.start));
                        self.touch = Some(t);
                        return;
                    }
                    if t.deferred {
                        t.deferred = false;
                        t.delivered = true;
                        out.push(self.touch_pointer(Phase::Down, t.id, t.start, MouseButton::Left));
                    }
                    out.push(Self::forward(e, p));
                    self.touch = Some(t);
                    return;
                }
                // A tap that wobbles a few pixels is still a tap
                if !t.deferred {
                    out.push(Self::forward(e, p));
                }
                self.touch = Some(t);
            }
            Phase::Up => {
                let Some(t) = self.touch.filter(|t| t.id == p.id) else {
                    return;
                };
                self.touch = None;
                self.hidden = true;
                if t.long_pressed && !t.panning {
                    self.lifted_held = Some(t.start);
                }
                if t.panning {
                    out.push(self.scroll(Vec2::ZERO, ScrollPhase::Released, t.start));
                    // A finger that rested before it lifted flings nothing
                    let velocity = if e.time - t.last_move > FLING_IDLE {
                        Vec2::ZERO
                    } else {
                        t.velocity
                    };
                    if velocity.length() >= MIN_FLING {
                        self.fling = Some(velocity);
                    } else {
                        out.push(self.scroll(Vec2::ZERO, ScrollPhase::MomentumEnded, t.start));
                    }
                } else if t.consumed {
                    // The long press had it
                } else if t.deferred {
                    // A tap: the press and the release arrive together, where the finger was
                    out.push(self.touch_pointer(Phase::Down, t.id, t.start, MouseButton::Left));
                    out.push(Self::forward(e, p));
                } else {
                    out.push(Self::forward(e, p));
                }
            }
            Phase::Cancel => {
                let Some(t) = self.touch.filter(|t| t.id == p.id) else {
                    return;
                };
                self.touch = None;
                self.hidden = true;
                if t.panning {
                    out.push(self.scroll(Vec2::ZERO, ScrollPhase::MomentumEnded, t.start));
                } else if t.delivered && !t.consumed {
                    out.push(Self::forward(e, p));
                }
            }
        }
    }

    // ---- time -----------------------------------------------------------------------------------

    fn step(&mut self, dt: f32, settings: &Settings, out: &mut Vec<Event>) {
        if dt <= 0.0 || !dt.is_finite() {
            return;
        }
        self.step_long_press(dt, settings);
        self.step_fling(dt, settings, out);
    }

    /// A finger that holds still long enough is a right click, where it went down.
    fn step_long_press(&mut self, dt: f32, settings: &Settings) {
        let Some(mut t) = self.touch else {
            return;
        };
        if t.moved || t.long_pressed || t.consumed {
            return;
        }
        t.held_for += dt;
        if t.held_for >= settings.long_press {
            t.long_pressed = true;
            // Only a handler that accepts the context action cancels the tap.
            self.context = Some(self.touch_pointer(Phase::Down, t.id, t.start, MouseButton::Right));
        }
        self.touch = Some(t);
    }

    /// A scroll that was let go of mid swipe goes on, slower every frame.
    fn step_fling(&mut self, dt: f32, settings: &Settings, out: &mut Vec<Event>) {
        let Some(velocity) = self.fling else {
            return;
        };
        let at = self.pan_origin;
        if velocity.length() < MIN_FLING {
            self.fling = None;
            out.push(self.scroll(Vec2::ZERO, ScrollPhase::MomentumEnded, at));
            return;
        }
        out.push(self.scroll(velocity * dt, ScrollPhase::Momentum, at));
        self.fling = Some(velocity * (-settings.friction * dt).exp());
    }
}
