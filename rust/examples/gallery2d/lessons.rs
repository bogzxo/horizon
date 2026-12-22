//! FirstSteps/GamepadExample, Game/TweenExample and Game/TransitionsExample.
use super::{Control, GalleryScene};
use horizon::{
    input::{Gamepad, GamepadBindings, GamepadInput as Pad, GamepadSnapshot, Gamepads},
    prelude::*,
    tween::{Easing, LoopMode, Tween},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
fn label(f: &mut Frame, pos: Vec2, s: &str, size: f32) {
    let _ = f.ui_canvas.text(&Font::ui(), s, pos, size, Color::WHITE);
}
fn label_colored(f: &mut Frame, pos: Vec2, s: &str, size: f32, color: Color) {
    let _ = f.ui_canvas.text(&Font::ui(), s, pos, size, color);
}

/// Everything the gamepads promise that doesn't take a gamepad to find out, on managers nobody else uses
/// (C# `GamepadExample.RunChecks`).
fn pad_contract_checks() -> Vec<(&'static str, bool)> {
    let mask = |inputs: &[Pad]| Pad::mask(inputs);
    let mut results = Vec::with_capacity(11);

    let mut b = GamepadBindings::default();
    b.bind_each("jump", &[Pad::A]).add("jump", Pad::DPadUp);
    results.push((
        "an action is on when one of its inputs is held",
        b.active("jump", mask(&[Pad::A]))
            && b.active("jump", mask(&[Pad::DPadUp]))
            && !b.active("jump", mask(&[Pad::B]))
            && !b.active("jump", 0)
            && b.is_bound("jump", Pad::A)
            && b.combinations_of("jump").len() == 2,
    ));

    let mut b = GamepadBindings::default();
    b.bind_each("jump", &[Pad::A])
        .bind_each("fire", &[Pad::B])
        .add_combination("special", &[Pad::A, Pad::B]);
    let both = mask(&[Pad::A, Pad::B]);
    results.push((
        "a combination needs all of its inputs, and takes over from what it is made of",
        b.active("special", both)
            && !b.active("jump", both)
            && !b.active("fire", both)
            && b.active("jump", mask(&[Pad::A]))
            && !b.active("special", mask(&[Pad::A])),
    ));

    let mut b = GamepadBindings::default();
    b.bind_each("jump", &[Pad::A]).bind_each("fire", &[Pad::B]);
    b.rebind("fire", &[Pad::A]);
    results.push((
        "rebinding takes the inputs away from whatever had them",
        b.active("fire", mask(&[Pad::A]))
            && !b.active("jump", mask(&[Pad::A]))
            && b.combinations_of("jump").is_empty()
            && b.action_names().contains(&"jump"),
    ));

    let mut b = GamepadBindings::default();
    b.bind_each("jump", &[Pad::A]).add("jump", Pad::B);
    let removed = b.remove("jump", &[Pad::B]) && !b.is_bound("jump", Pad::B);
    let described = b.describe("jump").contains('A');
    let unbound = b.unbind("jump") && !b.action_names().contains(&"jump");
    results.push((
        "bindings can be taken apart again and described",
        removed && described && unbound,
    ));

    let mut original = GamepadBindings::default();
    original.bind_each("jump", &[Pad::A]);
    let mut copy = original.clone();
    copy.rebind("jump", &[Pad::X]);
    results.push((
        "a copy of some bindings is its own",
        original.is_bound("jump", Pad::A)
            && !copy.is_bound("jump", Pad::A)
            && copy.is_bound("jump", Pad::X),
    ));

    let mut manager = Gamepads::default();
    let slot = manager.add_virtual_gamepad("Test", false).slot;
    let pad = manager.get_mut(slot).expect("the gamepad that was just added");
    pad.update(GamepadSnapshot::holding(&[Pad::A]));
    let pressed = pad.is_connected()
        && pad.is_virtual
        && pad.is_down(Pad::A)
        && pad.was_pressed(Pad::A)
        && pad.pressed_input() == Some(Pad::A)
        && pad.any_down();
    pad.update(GamepadSnapshot::holding(&[Pad::A]));
    let held = pad.is_down(Pad::A) && !pad.was_pressed(Pad::A);
    pad.update(GamepadSnapshot::default());
    results.push((
        "a gamepad that isn't a device reads as what it is handed",
        pressed && held && pad.was_released(Pad::A) && !pad.any_down() && pad.held_mask() == 0,
    ));

    let mut manager = Gamepads::default();
    let slot = manager.add_virtual_gamepad("Test", false).slot;
    let pad = manager.get_mut(slot).expect("the gamepad that was just added");
    pad.update(GamepadSnapshot::holding(&[
        Pad::LeftStickLeft,
        Pad::RightTrigger,
    ]));
    let pushed = pad.is_down(Pad::LeftStickLeft)
        && pad.is_down(Pad::RightTrigger)
        && pad.state.left_stick.x < -0.9
        && pad.state.right_trigger > 0.9;
    // Barely off the middle is a stick that doesn't sit still, not somebody steering
    pad.update(GamepadSnapshot {
        left_stick: vec2(-0.05, 0.0),
        right_trigger: 0.05,
        ..Default::default()
    });
    results.push((
        "sticks and triggers are held once they are pushed far enough",
        pushed
            && !pad.is_down(Pad::LeftStickLeft)
            && !pad.is_down(Pad::RightTrigger)
            && pad.state.left_stick == Vec2::ZERO,
    ));

    let mut manager = Gamepads::default();
    manager.default_bindings.bind_each("jump", &[Pad::A]);
    let first = manager.add_virtual_gamepad("First", false).slot;
    let second = manager.add_virtual_gamepad("Second", false).slot;
    manager
        .get_mut(second)
        .expect("the second gamepad")
        .bindings
        .rebind("jump", &[Pad::Y]);
    for slot in [first, second] {
        manager
            .get_mut(slot)
            .expect("a gamepad that was added")
            .update(GamepadSnapshot::holding(&[Pad::A]));
    }
    let own = manager.get(first).is_some_and(|p| p.is_action_down("jump") && p.was_action_pressed("jump"))
        && manager.get(second).is_some_and(|p| !p.is_action_down("jump"));
    manager.reset_bindings();
    if let Some(pad) = manager.get_mut(second) {
        pad.update(GamepadSnapshot::default());
        pad.update(GamepadSnapshot::holding(&[Pad::A]));
    }
    results.push((
        "a gamepad starts out with the bindings everybody gets, and its own from then on",
        own && manager.get(second).is_some_and(|p| p.is_action_down("jump"))
            && first == 0
            && second == 1
            && manager.try_get(1).is_some_and(|p| p.slot == second),
    ));

    let mut manager = Gamepads::default();
    manager
        .default_bindings
        .bind_each("left", &[Pad::DPadLeft])
        .bind_each("right", &[Pad::DPadRight])
        .bind_each("down", &[Pad::DPadDown])
        .bind_each("up", &[Pad::DPadUp]);
    let slot = manager.add_virtual_gamepad("Test", false).slot;
    let pad = manager.get_mut(slot).expect("the gamepad that was just added");
    pad.update(GamepadSnapshot::holding(&[Pad::DPadRight, Pad::DPadUp]));
    let direction = pad.direction("left", "right", "down", "up");
    results.push((
        "directions come out of four actions",
        direction.x > 0.0 && direction.y > 0.0,
    ));

    let mut manager = Gamepads::default();
    manager
        .default_bindings
        .bind_each("jump", &[Pad::A])
        .add_combination("special", &[Pad::A, Pad::B]);
    manager.default_bindings.deadzone = 0.3;
    let slot = manager.add_virtual_gamepad("Test", false).slot;
    if let Some(pad) = manager.get_mut(slot) {
        pad.bindings.rebind("jump", &[Pad::LeftTrigger]);
    }
    let written = manager.to_text();
    let mut other = Gamepads::default();
    let restored = other.add_virtual_gamepad("Test", false).slot;
    let mut problems = Vec::new();
    let loaded = other.load_text(&written, &mut problems);
    results.push((
        "everything is written as HIDL and read back the same",
        loaded
            && problems.is_empty()
            && other.to_text() == written
            && other.get(restored).is_some_and(|p| {
                p.bindings.is_bound("jump", Pad::LeftTrigger) && !p.bindings.is_bound("jump", Pad::A)
            })
            && other.default_bindings.active("special", mask(&[Pad::A, Pad::B]))
            && (other.default_bindings.deadzone - 0.3).abs() < 0.001,
    ));

    let mut manager = Gamepads::default();
    manager.default_bindings.bind_each("jump", &[Pad::A]);
    let before = manager.to_text();
    let (mut first, mut second) = (Vec::new(), Vec::new());
    let garbage = manager.load_text("let gamepads = {{{ not a file", &mut first);
    let missing = manager.load_text("let something_else = 1;", &mut second);
    results.push((
        "a file that makes no sense changes nothing and says so",
        !garbage
            && !first.is_empty()
            && !missing
            && !second.is_empty()
            && manager.to_text() == before,
    ));

    results
}

/// The gamepads of Horizon.Input. On the left is every gamepad there is with what is held on it and which
/// actions that makes, along with one that isn't a device at all and is driven from the keyboard.
pub struct Pads {
    /// The manager of the scene: the bindings every gamepad starts out with, and the gamepad that is not a device.
    pads: Gamepads,
    keyboard: usize,
    events: [u32; 3],
    checks: Vec<(&'static str, bool)>,
    last_touched: String,
}
const ACTIONS: [&str; 3] = ["jump", "fire", "special"];
/// What the keyboard holds down on the gamepad that isn't one.
const KEYS: [(Key, Pad); 7] = [
    (Key::W, Pad::DPadUp),
    (Key::A, Pad::DPadLeft),
    (Key::S, Pad::DPadDown),
    (Key::D, Pad::DPadRight),
    (Key::J, Pad::A),
    (Key::K, Pad::B),
    (Key::L, Pad::RightTrigger),
];
impl Pads {
    pub fn new() -> Self {
        let mut pads = Gamepads::default();
        // What every gamepad starts out bound to
        pads.default_bindings
            .bind_each("jump", &[Pad::A])
            .bind_each("fire", &[Pad::RightTrigger])
            .add_combination("fire", &[Pad::B])
            .add_combination("special", &[Pad::A, Pad::B]);
        let keyboard = pads.add_virtual_gamepad("Keyboard", false).slot;
        Self {
            pads,
            keyboard,
            events: [0; 3],
            checks: pad_contract_checks(),
            last_touched: "Keyboard".to_owned(),
        }
    }
    /// The bindings a gamepad is played with: its own, or the ones everybody starts out with when
    /// the engine made it before this scene was there to say what they are.
    fn bindings_of<'a>(&'a self, pad: &'a Gamepad) -> &'a GamepadBindings {
        if pad.bindings.action_names().is_empty() {
            &self.pads.default_bindings
        } else {
            &pad.bindings
        }
    }
}
impl GalleryScene for Pads {
    fn update(&mut self, c: &mut Scene2DContext<'_>, _: f32, _: bool) {
        // The keyboard's gamepad reads as whatever is held on the keyboard, before anybody asks it anything
        if let Some(pad) = self.pads.get_mut(self.keyboard) {
            pad.from_keyboard(c.input, &KEYS);
        }
        // The one something was pressed on last
        if let Some(pad) = self
            .pads
            .connected()
            .chain(c.input.gamepads.connected())
            .filter(|pad| pad.pressed_input().is_some())
            .last()
        {
            self.last_touched = pad.name.clone();
        }
        if let Some(pad) = self.pads.get(self.keyboard) {
            for (n, action) in ACTIONS.iter().enumerate() {
                if pad.was_action_pressed(action) {
                    self.events[n] += 1;
                }
            }
        }
    }
    fn render_ui(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        label(
            f,
            vec2(35., 95.),
            "WASD   d-pad     J / K   A / B     L   trigger     J + K   special",
            21.,
        );
        for (row, pad) in self
            .pads
            .connected()
            .chain(c.input.gamepads.connected())
            .enumerate()
        {
            let y = 160. + row as f32 * 126.;
            label(
                f,
                vec2(35., y),
                &format!(
                    "{}  {}{}    {:?}    left {:.2}    right {:.2}",
                    pad.slot,
                    pad.name,
                    if pad.is_virtual { "  (not a device)" } else { "" },
                    Pad::from_mask(pad.held_mask()),
                    pad.state.left_trigger,
                    pad.state.right_trigger
                ),
                17.,
            );
            for (i, stick) in [pad.state.left_stick, pad.state.right_stick]
                .into_iter()
                .enumerate()
            {
                let center = vec2(75. + i as f32 * 82., y + 58.);
                f.ui_canvas.circle(center, 31., Color::rgb(0.17, 0.22, 0.3));
                f.ui_canvas.circle(
                    center + stick * vec2(24., -24.),
                    7.,
                    Color::rgb(0.4, 0.9, 0.8),
                );
            }
            for (i, name) in ["jump", "fire", "special"].iter().enumerate() {
                let x = 250. + i as f32 * 165.;
                let active = self.bindings_of(pad).active(name, pad.held_mask());
                f.ui_canvas.fill_rect(
                    Rect::new(x, y + 37., 145., 42.),
                    if active {
                        Color::rgb(0.1, 0.6, 0.42)
                    } else {
                        Color::rgb(0.16, 0.19, 0.28)
                    },
                );
                label(
                    f,
                    vec2(x + 10., y + 47.),
                    &format!(
                        "{} {}",
                        name,
                        if row == 0 {
                            self.events[i].to_string()
                        } else {
                            String::new()
                        }
                    ),
                    17.,
                );
            }
        }
        label(
            f,
            vec2(35., c.viewport.height - 115.),
            &format!("last touched: {}", self.last_touched),
            16.,
        );
        // Right-hand contract checks panel matching C# GamepadExample.
        let panel_x = (c.viewport.width - 560.).max(780.);
        let panel = Rect::new(panel_x, 150., 525., 380.);
        f.ui_canvas
            .rounded_rect(panel, 8., Color::rgba(0.1, 0.12, 0.17, 0.92));
        let passed = self.checks.iter().filter(|(_, ok)| *ok).count();
        let all_ok = passed == self.checks.len();
        label_colored(
            f,
            vec2(panel.x + 20., panel.y + 18.),
            &format!("Checked as the scene started ({passed}/{})", self.checks.len()),
            20.,
            if all_ok {
                Color::rgb(0.6, 0.95, 0.65)
            } else {
                Color::rgb(1.0, 0.5, 0.45)
            },
        );
        for (i, (name, ok)) in self.checks.iter().enumerate() {
            label_colored(
                f,
                vec2(panel.x + 20., panel.y + 60. + i as f32 * 32.),
                &format!("{}  {name}", if *ok { "OK" } else { "FAIL" }),
                15.,
                if *ok {
                    Color::rgb(0.7, 0.95, 0.72)
                } else {
                    Color::rgb(1.0, 0.55, 0.5)
                },
            );
        }
    }
}
fn scalar(value: &Rc<Cell<f32>>, target: f32, time: f32) -> Tween {
    let read = value.clone();
    let write = value.clone();
    Tween::to_f32(move || read.get(), move |v| write.set(v), target, time)
}
pub struct Tracks {
    rows: Vec<(Easing, Rc<Cell<f32>>, Tween)>,
    paused: bool,
    age: f32,
    results: Vec<(&'static str, bool)>,
}
impl Tracks {
    pub fn new() -> Self {
        use Easing::*;
        let rows = [
            Linear, InQuad, OutQuad, InOutCubic, OutExpo, InOutCirc, OutBack, InOutBack,
            OutElastic, OutBounce,
        ]
        .into_iter()
        .map(|e| {
            let x = Rc::new(Cell::new(0.));
            let mut tween = scalar(&x, 1., 1.4)
                .set_easing(e)
                .set_loops(-1, LoopMode::PingPong);
            tween.play();
            (e, x, tween)
        })
        .collect();
        let sample = Rc::new(Cell::new(0.));
        let mut seq = Tween::sequence()
            .append(scalar(&sample, 10., 1.).set_easing(OutQuad))
            .append(scalar(&sample, 0., 1.))
            .build()
            .set_delay(0.25);
        seq.play();
        seq.tick(0.125);
        let mut results = vec![("delay holds", sample.get() == 0.)];
        seq.tick(0.625);
        results.push(("out quad leads linear", (sample.get() - 7.5).abs() < 0.01));
        seq.tick(0.5);
        results.push(("first endpoint", sample.get() == 10.));
        seq.tick(1.);
        results.push(("sequence returns", sample.get() == 0. && seq.is_completed()));
        let mut ping = scalar(&sample, 1., 1.).set_loops(2, LoopMode::PingPong);
        ping.play();
        ping.tick(1.5);
        results.push(("loop carries extra time", (sample.get() - 0.5).abs() < 0.01));
        ping.tick(0.5);
        results.push((
            "ping pong returns",
            sample.get() == 0. && ping.is_completed(),
        ));
        Self {
            rows,
            paused: false,
            age: 0.,
            results,
        }
    }
}
impl GalleryScene for Tracks {
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if c.input.pressed(Key::P) {
            self.paused = !self.paused;
        }
        if c.input.pressed(Key::Space) {
            self.age = 0.;
        }
        self.age += dt;
        if !self.paused {
            for (_, _, t) in &mut self.rows {
                t.tick(dt);
            }
        }
    }
    fn render_ui(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let k = (c.viewport.width / 1120.).min(c.viewport.height / 760.)
            * Easing::OutBack.apply((self.age / 0.5).min(1.));
        let center = c.viewport.center();
        for (i, (e, x, _)) in self.rows.iter().enumerate() {
            let p = center + vec2(-520., -235. + i as f32 * 53.) * k;
            label(f, p, &format!("{e:?}"), 18. * k);
            let a = p + vec2(175., 10.) * k;
            f.ui_canvas.line(
                a,
                a + vec2(360. * k, 0.),
                3. * k,
                Color::rgb(0.28, 0.36, 0.49),
            );
            f.ui_canvas.circle(
                a + vec2(360. * x.get() * k, 0.),
                8. * k,
                Color::rgb(1., 0.68, 0.3),
            );
        }
        for (i, (name, passed)) in self.results.iter().enumerate() {
            label(
                f,
                center + vec2(160., -220. + i as f32 * 43.) * k,
                &format!("{}    {name}", if *passed { "OK" } else { "FAIL" }),
                16. * k,
            );
        }
    }
    fn controls(&self) -> Vec<Control> {
        vec![
            Control {
                input: "Space",
                action: "pop panels in again",
            },
            Control {
                input: "P",
                action: "pause the markers",
            },
        ]
    }
}

struct Room {
    name: &'static str,
    bg: Color,
    ink: Color,
    points: Vec<(Vec2, f32, f32, f32, Color)>,
}
impl Room {
    fn new(index: usize, seed: u64) -> Self {
        let (name, bg, ink) = [
            (
                "Home",
                Color::rgb(0.27, 0.15, 0.3),
                Color::rgb(1., 0.72, 0.38),
            ),
            (
                "Night",
                Color::rgb(0.04, 0.06, 0.14),
                Color::rgb(0.95, 0.95, 0.86),
            ),
            (
                "Workshop",
                Color::rgb(0.05, 0.2, 0.2),
                Color::rgb(0.35, 0.95, 0.8),
            ),
        ][index];
        let mut rng = super::Rng::new(seed.wrapping_add(index as u64));
        let mut points = Vec::new();
        let tau = std::f32::consts::TAU;
        if index == 0 {
            for (radius, count, speed) in [(190., 5, 0.7), (270., 7, -0.45), (350., 10, 0.3)] {
                for i in 0..count {
                    points.push((
                        vec2(radius, 0.),
                        rng.range_f32(20., 36.),
                        speed,
                        tau * i as f32 / count as f32,
                        Color::rgb(1., 0.5, 0.6).lerp(Color::WHITE, rng.range_f32(0., 0.5)),
                    ));
                }
            }
        } else if index == 1 {
            for _ in 0..110 {
                points.push((
                    vec2(rng.range_f32(-800., 800.), rng.range_f32(-450., 450.)),
                    rng.range_f32(3., 10.),
                    rng.range_f32(1., 3.5),
                    rng.range_f32(0., tau),
                    Color::WHITE.lerp(Color::rgb(0.65, 0.78, 1.), rng.range_f32(0., 1.)),
                ));
            }
        }
        Self {
            name,
            bg,
            ink,
            points,
        }
    }
}
// Home stays in the gallery layer. Night is pushed over it, Workshop replaces
// Night, and popping Workshop reveals the same Home with its state intact.
#[derive(Default)]
struct Itinerary {
    auto: bool,
    slow: bool,
    visits: [u32; 3],
    effect: usize,
    returning: bool,
    leave_gallery_scene: bool,
}
pub struct Tour {
    art: Image,
    seed: u64,
    room: Room,
    index: usize,
    age: f32,
    leaving: bool,
    preloaded: bool,
    ready_at: f64,
    route: Rc<RefCell<Itinerary>>,
}
impl Tour {
    pub fn new(seed: u64) -> Result<Self, String> {
        Ok(Self {
            art: Image::decode(
                include_bytes!("../../../Horizon.Testing/Assets/examples/transitions/art.png"),
                horizon::graphics::Filter::Linear,
            )
            .map_err(|e| e.to_string())?,
            seed,
            room: Room::new(0, seed),
            index: 0,
            age: 0.,
            leaving: false,
            preloaded: false,
            ready_at: 0.,
            route: Rc::new(RefCell::new(Itinerary {
                auto: true,
                visits: [1, 0, 0],
                ..Default::default()
            })),
        })
    }
    fn next(&self) -> Self {
        Self {
            art: self.art.clone(),
            seed: self.seed,
            room: Room::new(self.index + 1, self.seed),
            index: self.index + 1,
            age: 0.,
            leaving: false,
            preloaded: false,
            ready_at: 0.,
            route: self.route.clone(),
        }
    }
    fn advance(&mut self, i: &InputState, commands: &mut SceneCommands, now: f64, dt: f32) {
        commands.request_redraw();
        let mut t = self.route.borrow_mut();
        if self.index == 0 && t.returning {
            t.returning = false;
            t.visits[0] += 1;
            self.age = 0.;
            self.leaving = false;
            self.preloaded = false;
            return;
        }
        if self.leaving || now < self.ready_at {
            return;
        }
        if self.index != 0 && i.pressed(Key::Escape) {
            t.auto = false;
            t.returning = true;
            t.leave_gallery_scene = true;
            self.leaving = true;
            commands.pop();
            return;
        }
        self.age += dt;
        let hit = |key, pad| i.pressed(key) || i.gamepads.connected().any(|g| g.was_pressed(pad));
        if hit(Key::S, Pad::LeftBumper) {
            t.slow = !t.slow;
            self.preloaded = false;
        }
        if hit(Key::T, Pad::Start) {
            t.auto = !t.auto;
            self.age = 0.;
        }
        let manual = [
            (Key::Number1, Pad::A),
            (Key::Number2, Pad::B),
            (Key::Number3, Pad::X),
            (Key::Number4, Pad::Y),
        ]
        .into_iter()
        .position(|(k, p)| hit(k, p));
        if manual.is_some() {
            t.auto = false;
        }
        if let Some(choice) = manual.or_else(|| (t.auto && self.age >= 4.5).then_some(t.effect)) {
            if t.auto {
                t.effect = (t.effect + 1) % 4;
            }
            let transition = match choice {
                0 => Some(SceneTransition::fade_through(
                    Color::rgb(0.03, 0.02, 0.06),
                    0.3,
                    0.45,
                )),
                1 => Some(SceneTransition::blur(22., 0.4, 0.45)),
                2 => Some(SceneTransition::rot(Color::BLACK, self.room.ink, self.age)),
                _ => None,
            };
            self.leaving = true;
            match (self.index, self.preloaded) {
                (0, true) => commands.push_preloaded::<Tour>(SceneBelow::Suspended, transition),
                (0, false) => commands.push_with(self.next(), SceneBelow::Suspended, transition),
                (1, true) => commands.replace_preloaded::<Tour>(transition),
                (1, false) => commands.replace(self.next(), transition),
                _ => {
                    t.returning = true;
                    commands.pop_with(transition);
                }
            }
        } else if self.index < 2
            && !self.preloaded
            && (hit(Key::P, Pad::RightBumper) || (t.auto && self.age >= 1.))
        {
            commands.preload(self.next());
            self.preloaded = true;
        }
    }
    fn draw_room(&self, v: Rect, f: &mut Frame) {
        f.clear_color = self.room.bg;
        let scale = (v.width / 1600.).min(v.height / 900.);
        let mut paint = |glow: bool, p: Vec2, size: Vec2, tint: Color| {
            let screen = v.center() + p * vec2(scale, -scale);
            f.canvas.sprite(
                &self.art,
                Rect::new(if glow { 0. } else { 64. }, 0., 64., 64.),
                Rect::from_min_size(screen - size * scale * 0.5, size * scale),
                tint,
            );
        };
        let ink = self.room.ink;
        let t = self.age;
        match self.index {
            0 => {
                let sun = vec2(20., 0.);
                paint(true, sun, Vec2::splat(760.), ink.with_alpha(0.45));
                paint(
                    false,
                    sun,
                    Vec2::splat(240. * (1. + 0.03 * (t * 1.7).sin())),
                    ink,
                );
                for &(radius, size, speed, phase, color) in &self.room.points {
                    let angle = phase + speed * t;
                    paint(
                        false,
                        sun + vec2(angle.cos(), 0.4 * angle.sin()) * radius.x,
                        Vec2::splat(size * (1. - 0.25 * angle.sin())),
                        color,
                    );
                }
            }
            1 => {
                for &(p, size, speed, phase, color) in &self.room.points {
                    paint(
                        false,
                        p,
                        Vec2::splat(size),
                        color.with_alpha(0.35 + 0.65 * (0.5 + 0.5 * (speed * t + phase).sin())),
                    );
                }
                paint(
                    true,
                    vec2(60., 110.),
                    Vec2::splat(440.),
                    Color::rgba(0.65, 0.78, 1., 0.3),
                );
                paint(
                    false,
                    vec2(60. + 30. * (0.4 * t).sin(), 110. + 14. * (0.7 * t).sin()),
                    Vec2::splat(170.),
                    ink,
                );
                for i in [0., 1., 2.] {
                    let age = t * (0.8 + i * 0.3);
                    let p = vec2(-300. + i * 500., 380. - i * 90.) - vec2(420., 150.) * age;
                    let wrapped =
                        (p + vec2(850., 500.)).rem_euclid(vec2(1700., 1000.)) - vec2(850., 500.);
                    paint(
                        true,
                        wrapped,
                        Vec2::splat(46.),
                        Color::WHITE.with_alpha(0.9),
                    );
                }
            }
            _ => {
                paint(
                    true,
                    vec2(20., -30.),
                    vec2(1000., 560.),
                    ink.with_alpha(0.25),
                );
                for y in 0..6 {
                    for x in 0..12 {
                        let wave = 0.5 + 0.5 * (t * 3. - x as f32 * 0.5 - y as f32 * 0.3).sin();
                        paint(
                            false,
                            vec2(20., -30.) + vec2(x as f32 - 5.5, y as f32 - 2.5) * 56.,
                            Vec2::splat(40. * (0.45 + 0.75 * wave)),
                            ink.lerp(Color::rgb(1., 0.85, 0.35), wave),
                        );
                    }
                }
            }
        }
    }
    fn hud(&self, v: Rect, f: &mut Frame) {
        let t = self.route.borrow();
        label(
            f,
            vec2(32., 100.),
            &format!(
                "{}    visit {}    next {}    slow {}    tour {}",
                self.room.name,
                t.visits[self.index],
                if self.index == 2 {
                    "persistent"
                } else if self.preloaded {
                    "preloaded"
                } else {
                    "fresh"
                },
                t.slow,
                t.auto
            ),
            22.,
        );
        label(
            f,
            vec2(32., v.height - 65.),
            "1 / A Fade    2 / B Blur    3 / X Rot    4 / Y Cut    P / RB Preload    S / LB Slow    T / Start Tour",
            17.,
        );
    }
}
impl GalleryScene for Tour {
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        self.advance(c.input, c.commands, c.runtime, dt);
    }
    fn return_to_menu(&self) -> bool {
        self.route.borrow().leave_gallery_scene
    }
    fn clear_color(&self) -> Color {
        self.room.bg
    }
    fn render_world(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame) {
        self.draw_room(c.viewport, f);
    }
    fn render_ui(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        self.hud(c.viewport, f);
    }
}
impl Scene for Tour {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        // Model a one-second setup without sleeping on the browser event loop.
        self.ready_at = c.runtime + if self.route.borrow().slow { 1. } else { 0. };
    }
    fn on_shown(&mut self, _: &mut SceneContext<'_>) {
        self.route.borrow_mut().visits[self.index] += 1;
    }
    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        self.advance(c.input, c.commands, c.runtime, dt);
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        f.presentation = Default::default();
        if c.runtime < self.ready_at {
            c.report_unfinished();
            label(f, c.viewport.center(), "Setting up...", 20.);
            return;
        }
        self.draw_room(c.viewport, f);
        self.hud(c.viewport, f);
    }
}
