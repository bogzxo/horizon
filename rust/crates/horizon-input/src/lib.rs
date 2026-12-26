//! Platform-neutral, replayable input. Feed events as they arrive and call
//! `end_frame` only after *all* consumers have seen this frame's edges.
pub mod backend;
mod gamepad;
mod gamepad_file;
mod gesture;
mod keyboard;
mod keys;
mod script;
pub use backend::*;
pub use gamepad::*;
pub use gamepad_file::GamepadValue;
pub use gesture::*;
use glam::{Affine2, Vec2};
pub use keyboard::*;
pub use keys::{Key, MouseButton};
pub use script::*;
use std::{collections::BTreeMap, ops::Range};

pub const MOUSE_BUTTON_SLOTS: usize = 12;
pub const NOTCH_POINTS: f32 = 48.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Modifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub super_key: bool,
}
impl Modifiers {
    pub fn primary(self) -> bool {
        if cfg!(target_os = "macos") {
            self.super_key
        } else {
            self.control
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Move,
    Up,
    Cancel,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    #[default]
    Mouse,
    Touch,
    Pen,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    pub id: u64,
    pub kind: PointerKind,
    pub phase: Phase,
    pub position: Vec2,
    pub button: MouseButton,
    pub pressure: f32,
    pub tilt: Vec2,
    pub eraser: bool,
}
impl Pointer {
    pub fn mouse(phase: Phase, position: Vec2, button: MouseButton) -> Self {
        Self {
            id: 0,
            kind: PointerKind::Mouse,
            phase,
            position,
            button,
            pressure: 0.,
            tilt: Vec2::ZERO,
            eraser: false,
        }
    }
    pub fn touch(id: u64, phase: Phase, position: Vec2, pressure: f32) -> Self {
        Self {
            id,
            kind: PointerKind::Touch,
            pressure,
            ..Self::mouse(phase, position, MouseButton::Left)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollUnit {
    Lines,
    Pixels,
    Pages,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ScrollPhase {
    #[default]
    None,
    Touching,
    Released,
    Momentum,
    MomentumEnded,
    MayBegin,
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroll {
    pub delta: Vec2,
    pub unit: ScrollUnit,
    pub phase: ScrollPhase,
}
impl Scroll {
    pub fn lines(delta: Vec2) -> Self {
        Self {
            delta,
            unit: ScrollUnit::Lines,
            phase: ScrollPhase::None,
        }
    }
    pub fn pixels(self, page: Vec2) -> Vec2 {
        match self.unit {
            ScrollUnit::Lines => self.delta * NOTCH_POINTS,
            ScrollUnit::Pixels => self.delta,
            ScrollUnit::Pages => self.delta * page,
        }
    }
    /// Whether the system goes on with a swipe by itself, the fingers being up. Moving on is what is
    /// expected then. A zoom or a choice is over with the fingers.
    pub fn glides(&self) -> bool {
        matches!(self.phase, ScrollPhase::Momentum | ScrollPhase::MomentumEnded)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    Key {
        key: Key,
        down: bool,
        repeat: bool,
    },
    Modifiers(Modifiers),
    Text(String),
    Composition {
        text: String,
        cursor: Option<Range<usize>>,
    },
    Paste(String),
    Pointer(Pointer),
    /// How far the mouse itself has moved, whatever the pointer did, for a game that holds the pointer. The UI hands its
    /// widgets where the pointer is instead, with each move of the pointer.
    MouseMotion(Vec2),
    Scroll(Scroll),
    Magnify(f32),
    SmartMagnify,
    Swipe(Vec2),
    Rotate(f32),
    Pressure {
        stage: u8,
        pressure: f32,
    },
    ForceClick,
    Focus(bool),
    GamepadConnected {
        id: u64,
        name: String,
    },
    GamepadDisconnected(u64),
    GamepadState {
        id: u64,
        state: GamepadSnapshot,
    },
}
impl InputEvent {
    pub fn key(key: Key, down: bool) -> Self {
        Self::Key {
            key,
            down,
            repeat: false,
        }
    }
    pub fn mouse(button: MouseButton, down: bool, position: Vec2) -> Self {
        Self::Pointer(Pointer::mouse(
            if down { Phase::Down } else { Phase::Up },
            position,
            button,
        ))
    }
    pub fn moved(position: Vec2) -> Self {
        Self::Pointer(Pointer::mouse(Phase::Move, position, MouseButton::Unknown))
    }

    /// Whether it comes from the keyboard: a key, what it types or what is composed or pasted.
    pub const fn is_typing(&self) -> bool {
        matches!(
            self,
            Self::Key { .. }
                | Self::Modifiers(_)
                | Self::Text(_)
                | Self::Composition { .. }
                | Self::Paste(_)
        )
    }
}
/// Keyboard modifiers and mouse position at the time of the event, even when
/// a later event changed them before the simulation read the queue.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub time: f64,
    pub event: InputEvent,
    pub modifiers: Modifiers,
    pub mouse: Vec2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ButtonState {
    pub down: bool,
    pub pressed: bool,
    pub released: bool,
    pub repeated: bool,
}
impl ButtonState {
    fn set(&mut self, down: bool, repeat: bool) {
        // An auto-repeat of a key never seen going down (focus came back mid-hold, a dropped
        // event) is the press itself, so the edge is not lost and `repeated` stays honest.
        let repeat = repeat && self.down;
        self.pressed |= down && !self.down && !repeat;
        self.released |= !down && self.down;
        self.repeated |= repeat && down;
        self.down = down;
    }
    fn end_frame(&mut self) {
        *self = Self {
            down: self.down,
            ..Default::default()
        }
    }
    pub fn triggered(self) -> bool {
        self.pressed || self.repeated
    }
}

#[derive(Debug, Clone)]
pub struct InputState {
    keys: [ButtonState; Key::Menu as usize + 1],
    buttons: [ButtonState; MOUSE_BUTTON_SLOTS],
    events: Vec<Event>,
    contacts: BTreeMap<u64, Pointer>,
    pub modifiers: Modifiers,
    pub mouse: Vec2,
    pub mouse_delta: Vec2,
    pub relative_motion: Vec2,
    /// In wheel notches. For precise trackpad, page or phase information read `events()`.
    pub scroll: Vec2,
    pub text: String,
    pub composition: Option<(String, Option<Range<usize>>)>,
    pub focused: bool,
    pub gamepads: Gamepads,
    has_position: bool,
    /// The pointer went out of the window and hasn't come back.
    is_outside: bool,
    touch: TouchTracker,
    scroll_gesture: ScrollGesture,
    gestures: GestureState,
    pen: PenSample,
}
impl Default for InputState {
    fn default() -> Self {
        Self {
            keys: [ButtonState::default(); Key::Menu as usize + 1],
            buttons: [ButtonState::default(); MOUSE_BUTTON_SLOTS],
            events: Vec::new(),
            contacts: BTreeMap::new(),
            modifiers: Modifiers::default(),
            mouse: Vec2::ZERO,
            mouse_delta: Vec2::ZERO,
            relative_motion: Vec2::ZERO,
            scroll: Vec2::ZERO,
            text: String::new(),
            composition: None,
            focused: true,
            gamepads: Gamepads::default(),
            has_position: false,
            is_outside: false,
            touch: TouchTracker::default(),
            scroll_gesture: ScrollGesture::default(),
            gestures: GestureState::default(),
            pen: PenSample::default(),
        }
    }
}
impl InputState {
    /// Start a new logical coordinate space without converting a DPI change to mouse motion.
    /// Keep button, capture and accumulated input intact until the next pointer event.
    pub fn reset_pointer_origin(&mut self) {
        self.has_position = false;
    }

    /// The pointer went out of the window. `mouse` stays where it was last, for a game that aims with it.
    pub fn pointer_left(&mut self) {
        self.is_outside = true;
    }

    pub fn pointer_entered(&mut self) {
        self.is_outside = false;
    }

    /// Whether there is nothing in the window that the pointer is over. What holds the pointer goes on outside of it, so
    /// that isn't so while a button is down.
    pub fn is_pointer_away(&self) -> bool {
        self.is_outside && !self.buttons.iter().any(|button| button.down)
    }

    pub fn events(&self) -> &[Event] {
        &self.events
    }
    /// The same input for something that is shown `scale` times as big as it was laid out. All that says where the pointer
    /// is or how far something moved on the screen is in the units of its layout then.
    pub fn shown_at(&self, scale: f32) -> Self {
        let mut seen = self.clone();
        if !scale.is_finite() || scale <= 0.0 || scale == 1.0 {
            return seen;
        }
        for place in [&mut seen.mouse, &mut seen.mouse_delta, &mut seen.relative_motion] {
            *place /= scale;
        }
        for contact in seen.contacts.values_mut() {
            contact.position /= scale;
        }
        for event in &mut seen.events {
            event.mouse /= scale;
            match &mut event.event {
                InputEvent::Pointer(pointer) => pointer.position /= scale,
                InputEvent::MouseMotion(way) | InputEvent::Swipe(way) => *way /= scale,
                InputEvent::Scroll(scroll) if scroll.unit == ScrollUnit::Pixels => scroll.delta /= scale,
                _ => {}
            }
        }
        seen
    }
    pub fn key(&self, key: Key) -> ButtonState {
        key.index().map(|i| self.keys[i]).unwrap_or_default()
    }
    pub fn down(&self, key: Key) -> bool {
        self.key(key).down
    }
    pub fn pressed(&self, key: Key) -> bool {
        self.key(key).pressed
    }
    pub fn released(&self, key: Key) -> bool {
        self.key(key).released
    }
    pub fn button(&self, button: MouseButton) -> ButtonState {
        button.index().map(|i| self.buttons[i]).unwrap_or_default()
    }
    pub fn mouse_in(&self, world_to_screen: Affine2) -> Vec2 {
        world_to_screen.inverse().transform_point2(self.mouse)
    }
    pub fn contacts(&self) -> impl Iterator<Item = &Pointer> {
        self.contacts.values()
    }
    /// Finger and pen contacts with per-frame edges. Unlike `contacts()`, a contact that
    /// went down and up inside one frame is present, with both flags set, until `end_frame`.
    pub fn touches(&self) -> &[TouchPoint] {
        self.touch.points()
    }
    /// How many contacts are down right now, not counting ones let go of this frame.
    pub fn touch_count(&self) -> usize {
        self.touch.count()
    }
    /// A contact by id, one let go of this frame included.
    pub fn touch(&self, id: u64) -> Option<&TouchPoint> {
        self.touch.get(id)
    }
    /// Trackpad scroll phase, momentum and finger state for this frame.
    pub fn scroll_gesture(&self) -> &ScrollGesture {
        &self.scroll_gesture
    }
    /// Scroll delivered by page this frame, in pages. Not part of `scroll` (wheel notches).
    pub fn page_scroll(&self) -> Vec2 {
        self.scroll_gesture.pages()
    }
    /// Pinch, rotate, swipe, smart zoom and force-touch state for this frame.
    pub fn gestures(&self) -> &GestureState {
        &self.gestures
    }
    /// The last pen sample (tilt, eraser end, pressure).
    pub fn pen(&self) -> PenSample {
        self.pen
    }
    /// Every key that is down right now.
    pub fn keys_down(&self) -> impl Iterator<Item = Key> + '_ {
        Key::ALL.iter().copied().filter(|&k| self.down(k))
    }
    pub fn axis(&self, negative: Key, positive: Key) -> f32 {
        (self.down(positive) as i8 - self.down(negative) as i8) as f32
    }
    pub fn direction(&self, left: Key, right: Key, down: Key, up: Key) -> Vec2 {
        Vec2::new(self.axis(left, right), self.axis(down, up)).clamp_length_max(1.)
    }
    pub fn push(&mut self, event: InputEvent) {
        self.push_at(0., event)
    }
    pub fn push_at(&mut self, time: f64, event: InputEvent) {
        let event = self.sanitize(event);
        let mut belongs = None;
        match &event {
            // A press ends a glide, and so does leaving the window. The system goes on sending it.
            InputEvent::Pointer(Pointer { phase: Phase::Down, .. }) | InputEvent::Focus(false)
                if self.scroll_gesture.stop_glide() =>
            {
                let end = Scroll { delta: Vec2::ZERO, unit: ScrollUnit::Pixels, phase: ScrollPhase::MomentumEnded };
                self.scroll_gesture.hear(&end, time);
                let (mouse, modifiers) = self.scroll_gesture.belongs_to(&end, self.mouse, self.modifiers);
                self.events.push(Event { time, event: InputEvent::Scroll(end), modifiers, mouse });
            }
            InputEvent::Scroll(s) if self.scroll_gesture.is_over(s) => return,
            InputEvent::Scroll(s) => {
                belongs = Some(self.scroll_gesture.belongs_to(s, self.mouse, self.modifiers));
            }
            _ => {}
        }
        match &event {
            InputEvent::Key { key, down, repeat } => {
                if let Some(i) = key.index() {
                    self.keys[i].set(*down, *repeat)
                }
                match key {
                    Key::ShiftLeft | Key::ShiftRight => {
                        self.modifiers.shift =
                            self.down(Key::ShiftLeft) || self.down(Key::ShiftRight)
                    }
                    Key::ControlLeft | Key::ControlRight => {
                        self.modifiers.control =
                            self.down(Key::ControlLeft) || self.down(Key::ControlRight)
                    }
                    Key::AltLeft | Key::AltRight => {
                        self.modifiers.alt = self.down(Key::AltLeft) || self.down(Key::AltRight)
                    }
                    Key::SuperLeft | Key::SuperRight => {
                        self.modifiers.super_key =
                            self.down(Key::SuperLeft) || self.down(Key::SuperRight)
                    }
                    _ => {}
                }
            }
            InputEvent::Modifiers(mods) => self.modifiers = *mods,
            InputEvent::Text(text) => {
                self.text.push_str(text);
                self.composition = None
            }
            InputEvent::Composition { text, cursor } => {
                self.composition = (!text.is_empty()).then(|| (text.clone(), cursor.clone()))
            }
            InputEvent::Pointer(p) if p.kind == PointerKind::Mouse => {
                self.pen.hear(p);
                if self.has_position {
                    self.mouse_delta += p.position - self.mouse;
                }
                self.mouse = p.position;
                self.has_position = true;
                // With a button down it is still said where the pointer is outside. Without one it is back.
                self.is_outside &= p.phase == Phase::Up || self.buttons.iter().any(|button| button.down);
                if p.phase == Phase::Cancel {
                    for b in &mut self.buttons {
                        b.set(false, false)
                    }
                    self.gestures.cancel();
                    self.scroll_gesture.release_fingers();
                } else if let Some(i) = p.button.index()
                    && p.phase != Phase::Move
                {
                    self.buttons[i].set(p.phase == Phase::Down, false)
                }
            }
            InputEvent::Pointer(p) => {
                self.pen.hear(p);
                self.touch.apply(p);
                match p.phase {
                    Phase::Down => {
                        self.contacts.insert(p.id, *p);
                    }
                    Phase::Move => {
                        if let Some(c) = self.contacts.get_mut(&p.id) {
                            *c = *p
                        }
                    }
                    Phase::Up | Phase::Cancel => {
                        self.contacts.remove(&p.id);
                    }
                }
            }
            InputEvent::MouseMotion(d) => self.relative_motion += *d,
            InputEvent::Scroll(s) => {
                let notches = self.scroll_gesture.hear(s, time);
                self.scroll += notches;
            }
            InputEvent::Magnify(amount) => self.gestures.hear_magnify(*amount),
            InputEvent::SmartMagnify => self.gestures.hear_smart_magnify(),
            InputEvent::Swipe(delta) => self.gestures.hear_swipe(*delta),
            InputEvent::Rotate(delta) => self.gestures.hear_rotate(*delta),
            InputEvent::Pressure { stage, pressure } => {
                self.gestures.hear_pressure(*stage, *pressure)
            }
            InputEvent::ForceClick => self.gestures.hear_force_click(),
            InputEvent::Focus(focused) => {
                self.focused = *focused;
                if *focused {
                    // The pointer may have moved while another window had it.
                    self.has_position = false;
                } else {
                    self.contacts.clear();
                    self.touch.cancel_all();
                    self.scroll_gesture.release_fingers();
                    self.gestures.cancel();
                    self.pen = PenSample::default();
                    self.modifiers = Modifiers::default();
                    self.composition = None;
                    self.has_position = false;
                    for b in self.keys.iter_mut().chain(&mut self.buttons) {
                        b.set(false, false)
                    }
                }
            }
            InputEvent::GamepadConnected { id, name } => {
                self.gamepads.connect(*id, name);
            }
            InputEvent::GamepadDisconnected(id) => self.gamepads.disconnect(*id),
            InputEvent::GamepadState { id, state } => {
                self.gamepads.hear(*id, *state);
            }
            _ => {}
        }
        let (mouse, modifiers) = belongs.unwrap_or((self.mouse, self.modifiers));
        self.events.push(Event { time, event, modifiers, mouse });
    }
    /// The same frame without what the keyboard did from the event `from` on, and what was left out. For
    /// a host that lets a key take effect before it hands on the ones typed after it.
    pub fn without_typing_from(&self, from: usize) -> (Self, Vec<Event>) {
        let mut kept = self.clone();
        let mut left = Vec::new();
        let mut at = 0;
        kept.events.retain(|event| {
            at += 1;
            let leaves = at > from && event.event.is_typing();
            if leaves {
                left.push(event.clone());
            }
            !leaves
        });
        if left.is_empty() {
            return (kept, left);
        }
        // How the keys were before this frame, then what is left of what happened to them.
        let of = |wanted: Key| {
            move |event: &Event| match &event.event {
                InputEvent::Key { key, down, repeat } if *key == wanted => Some((*down, *repeat)),
                _ => None,
            }
        };
        for event in &left {
            let InputEvent::Key { key, .. } = &event.event else {
                continue;
            };
            let Some(index) = key.index() else {
                continue;
            };
            let first = self.events.iter().find_map(of(*key));
            let mut state = ButtonState {
                down: first != Some((true, false)),
                ..ButtonState::default()
            };
            for (down, repeat) in kept.events.iter().filter_map(of(*key)) {
                state.set(down, repeat);
            }
            kept.keys[index] = state;
        }
        kept.text.clear();
        kept.composition = None;
        for event in &kept.events {
            match &event.event {
                InputEvent::Text(text) => kept.text.push_str(text),
                InputEvent::Composition { text, cursor } => {
                    kept.composition = (!text.is_empty()).then(|| (text.clone(), cursor.clone()));
                }
                _ => {}
            }
        }
        let last = kept.events.iter().rfind(|event| event.event.is_typing());
        kept.modifiers = last.unwrap_or(&left[0]).modifiers;
        (kept, left)
    }
    pub fn end_frame(&mut self) {
        for b in self.keys.iter_mut().chain(&mut self.buttons) {
            b.end_frame()
        }
        self.mouse_delta = Vec2::ZERO;
        self.relative_motion = Vec2::ZERO;
        self.scroll = Vec2::ZERO;
        self.events.clear();
        self.text.clear();
        self.touch.end_frame();
        self.scroll_gesture.end_frame();
        self.gestures.end_frame();
        self.gamepads.end_frame();
    }
    /// Makes untrusted platform values safe to accumulate: non-finite positions keep the
    /// last known one, deltas become finite, pressure is 0..=1 and tilt within 90 degrees.
    fn sanitize(&self, event: InputEvent) -> InputEvent {
        match event {
            InputEvent::Pointer(mut p) => {
                if !p.position.is_finite() {
                    let last = if p.kind == PointerKind::Mouse {
                        self.mouse
                    } else {
                        self.contacts.get(&p.id).map_or(Vec2::ZERO, |c| c.position)
                    };
                    p.position = Vec2::new(
                        if p.position.x.is_finite() {
                            p.position.x
                        } else {
                            last.x
                        },
                        if p.position.y.is_finite() {
                            p.position.y
                        } else {
                            last.y
                        },
                    );
                }
                p.pressure = normalize_pressure(p.pressure);
                p.tilt = normalize_tilt(p.tilt);
                InputEvent::Pointer(p)
            }
            InputEvent::MouseMotion(d) => InputEvent::MouseMotion(finite2(d)),
            InputEvent::Scroll(mut s) => {
                s.delta = finite2(s.delta);
                InputEvent::Scroll(s)
            }
            InputEvent::Swipe(d) => InputEvent::Swipe(finite2(d)),
            InputEvent::Magnify(d) if !d.is_finite() => InputEvent::Magnify(0.),
            InputEvent::Rotate(d) if !d.is_finite() => InputEvent::Rotate(0.),
            InputEvent::Pressure { stage, pressure } => InputEvent::Pressure {
                stage,
                pressure: normalize_pressure(pressure),
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn swipe(phase: ScrollPhase, y: f32) -> InputEvent {
        InputEvent::Scroll(Scroll { delta: Vec2::new(0., y), unit: ScrollUnit::Pixels, phase })
    }
    #[test]
    fn a_glide_goes_with_its_swipe_and_ends_at_a_press() {
        let mut input = InputState::default();
        input.push(InputEvent::moved(Vec2::new(10., 10.)));
        input.push(swipe(ScrollPhase::MayBegin, 0.));
        input.push(swipe(ScrollPhase::Touching, 5.));
        input.push(swipe(ScrollPhase::Released, 0.));
        input.end_frame();
        // The pointer goes elsewhere and Command comes down while it glides.
        input.push(InputEvent::moved(Vec2::new(300., 10.)));
        input.push(InputEvent::Modifiers(Modifiers { super_key: true, ..Default::default() }));
        input.push(swipe(ScrollPhase::Momentum, 4.));
        let glide = input.events().last().unwrap();
        assert_eq!((glide.mouse, glide.modifiers), (Vec2::new(10., 10.), Modifiers::default()));
        assert_eq!(input.mouse, Vec2::new(300., 10.));
        input.end_frame();

        input.push(InputEvent::mouse(MouseButton::Left, true, input.mouse));
        input.push(swipe(ScrollPhase::Momentum, 3.));
        input.push(swipe(ScrollPhase::MomentumEnded, 0.));
        let phases: Vec<_> = input
            .events()
            .iter()
            .filter_map(|e| matches!(e.event, InputEvent::Scroll(_)).then_some((&e.event, e.mouse)))
            .collect();
        assert_eq!(phases, [(&swipe(ScrollPhase::MomentumEnded, 0.), Vec2::new(10., 10.))]);
        input.end_frame();

        // The next swipe is a new one, under the pointer.
        input.push(swipe(ScrollPhase::Touching, 2.));
        input.push(swipe(ScrollPhase::Released, 0.));
        input.push(swipe(ScrollPhase::Momentum, 1.));
        assert_eq!(input.events().len(), 3);
        assert!(input.events().iter().all(|e| e.mouse == Vec2::new(300., 10.)));
    }
    #[test]
    fn a_swipe_makes_a_step_of_every_so_many_points() {
        let mut steps = SwipeSteps::default();
        assert_eq!((0..10).map(|_| steps.take(5., 20.)).sum::<i32>(), 2);
        // Turning back begins anew.
        assert_eq!(steps.take(-15., 20.), 0);
        assert_eq!(steps.take(-5., 20.), -1);
    }
    #[test]
    fn a_frame_can_be_split_between_two_keys() {
        let mut input = InputState::default();
        input.push(InputEvent::key(Key::B, true));
        input.end_frame();
        input.push(InputEvent::key(Key::B, false));
        input.push(InputEvent::key(Key::A, true));
        input.push(InputEvent::Text("a".into()));
        input.push(InputEvent::moved(Vec2::new(3.0, 4.0)));
        input.push(InputEvent::key(Key::A, false));
        input.push(InputEvent::key(Key::B, true));
        input.push(InputEvent::Text("b".into()));

        let (first, rest) = input.without_typing_from(3);
        assert_eq!((first.text.as_str(), first.events().len()), ("a", 4));
        assert!(first.pressed(Key::A) && first.down(Key::A) && !first.released(Key::A));
        assert!(first.released(Key::B) && !first.down(Key::B));
        assert_eq!(first.mouse, Vec2::new(3.0, 4.0));

        // What was left out gives the rest of the frame when it is pushed after it.
        let mut second = first;
        second.end_frame();
        for event in rest {
            second.push_at(event.time, event.event);
        }
        assert_eq!(second.text, "b");
        assert!(second.released(Key::A) && !second.down(Key::A));
        assert!(second.pressed(Key::B) && second.down(Key::B));

        // Nothing typed is left out of a frame that ends there.
        assert!(input.without_typing_from(7).1.is_empty());
        // A key that was held before is held again when all of the frame is left out.
        assert!(input.without_typing_from(0).0.down(Key::B));
    }
    #[test]
    fn quick_tap_keeps_both_edges() {
        let mut i = InputState::default();
        i.push(InputEvent::key(Key::ShiftLeft, true));
        i.push(InputEvent::key(Key::A, true));
        i.push(InputEvent::key(Key::A, false));
        i.push(InputEvent::key(Key::ShiftLeft, false));
        assert!(i.pressed(Key::A) && i.released(Key::A) && !i.down(Key::A));
        assert!(i.events()[1].modifiers.shift && !i.modifiers.shift);
        i.end_frame();
        assert_eq!(i.key(Key::A), ButtonState::default());
        assert!(i.events().is_empty());
    }
    #[test]
    fn repeat_and_ime_are_independent() {
        let mut i = InputState::default();
        i.push(InputEvent::key(Key::W, true));
        i.end_frame();
        i.push(InputEvent::Key {
            key: Key::W,
            down: true,
            repeat: true,
        });
        i.push(InputEvent::Composition {
            text: "wo".into(),
            cursor: Some(1..2),
        });
        assert!(!i.pressed(Key::W) && i.key(Key::W).triggered());
        assert!(i.text.is_empty());
        i.push(InputEvent::Text("æˆ‘".into()));
        assert!(i.composition.is_none());
        assert_eq!(i.text, "æˆ‘");
        i.push(InputEvent::Focus(false));
        assert!(i.released(Key::W));
    }
    #[test]
    fn what_is_shown_twice_as_big_has_the_pointer_half_as_far() {
        let mut input = InputState::default();
        input.push(InputEvent::mouse(MouseButton::Left, true, Vec2::new(40., 20.)));
        input.push(InputEvent::Scroll(Scroll::lines(Vec2::Y)));
        input.push(InputEvent::Scroll(Scroll { delta: Vec2::new(0., 8.), unit: ScrollUnit::Pixels, phase: ScrollPhase::None }));
        let seen = input.shown_at(2.);
        assert_eq!(seen.mouse, Vec2::new(20., 10.));
        assert!(seen.button(MouseButton::Left).pressed);
        let InputEvent::Pointer(pointer) = &seen.events()[0].event else { panic!() };
        assert_eq!((pointer.position, seen.events()[0].mouse), (Vec2::new(20., 10.), Vec2::new(20., 10.)));
        // A notch of the wheel is one at any size.
        let deltas = seen.events()[1..].iter().map(|event| match event.event {
            InputEvent::Scroll(scroll) => scroll.delta.y,
            _ => panic!(),
        });
        assert_eq!(deltas.collect::<Vec<_>>(), [1., 4.]);
        assert_eq!(input.shown_at(1.).mouse, input.mouse);
    }
    #[test]
    fn pointers_do_not_alias_and_cancel_clears_capture() {
        let mut i = InputState::default();
        i.push(InputEvent::mouse(MouseButton::Left, true, Vec2::splat(10.)));
        i.push(InputEvent::Pointer(Pointer::touch(
            0,
            Phase::Down,
            Vec2::ZERO,
            1.,
        )));
        i.push(InputEvent::moved(Vec2::splat(12.)));
        assert_eq!(i.mouse_delta, Vec2::splat(2.));
        assert_eq!(i.contacts().count(), 1);
        i.push(InputEvent::Focus(false));
        assert!(i.button(MouseButton::Left).released);
        assert_eq!(i.contacts().count(), 0);
    }
}
