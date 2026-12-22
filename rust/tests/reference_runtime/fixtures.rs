//! Shared fixtures for the reference runtime tests: a scene that records everything the
//! engine does to it, engines with a binary-exact fixed step, and a world component
//! that records the pose it was drawn at.
//!
//! Every rate used by the tests is a power of two (64 or 128 Hz) so that each step,
//! remainder and interpolation alpha is exactly representable in `f32` and `f64`. The
//! C# tests that use 100 or 120 Hz are ported at those rates only where the Rust API
//! does not round them (the `SimulationLoop` ones in `pacing.rs`).
#![allow(dead_code)]

use horizon::prelude::*;
use horizon::scene::DrawContext;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Everything a probe scene was told, as `"name:what"`.
pub type Log = Rc<RefCell<Vec<String>>>;

/// Empties and returns what was logged since the last call.
pub fn take(log: &Log) -> Vec<String> {
    std::mem::take(&mut *log.borrow_mut())
}

/// An engine with the given fixed rate and catch-up cap, whose capture options are
/// the plain defaults so a `HORIZON_*` environment variable cannot change a test.
pub fn engine_with(physics_hz: u32, max_catch_up: usize) -> GameEngine {
    let mut config = EngineConfig::new("reference", 320, 180);
    config.physics_hz = physics_hz;
    config.max_catch_up = max_catch_up;
    GameEngine::new(config).with_capture(CaptureOptions::default())
}

pub fn engine(physics_hz: u32) -> GameEngine {
    engine_with(physics_hz, 8)
}

/// What a scene read from the input at one callback.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Sample {
    pub pressed_a: bool,
    pub released_a: bool,
    pub down_a: bool,
    pub down_w: bool,
    pub text: String,
    pub scroll_y: f32,
    pub left_pressed: bool,
    pub left_released: bool,
    pub mouse_delta_x: f32,
}

impl Sample {
    pub fn of(input: &InputState) -> Self {
        Self {
            pressed_a: input.pressed(Key::A),
            released_a: input.released(Key::A),
            down_a: input.down(Key::A),
            down_w: input.down(Key::W),
            text: input.text.clone(),
            scroll_y: input.scroll.y,
            left_pressed: input.button(MouseButton::Left).pressed,
            left_released: input.button(MouseButton::Left).released,
            mouse_delta_x: input.mouse_delta.x,
        }
    }
}

/// Counters a test keeps after the scene has moved into the engine.
#[derive(Default)]
pub struct Stats {
    pub updates: Cell<u32>,
    pub fixed: Cell<u32>,
    pub draws: Cell<u32>,
    pub drops: Cell<u32>,
    /// The scene's own clock (`SceneContext::time`) at its last update.
    pub time: Cell<f64>,
    pub update_dt: RefCell<Vec<f32>>,
    pub fixed_dt: RefCell<Vec<f32>>,
    pub draw_dt: RefCell<Vec<f32>>,
    pub draw_alpha: RefCell<Vec<f32>>,
    pub update_input: RefCell<Vec<Sample>>,
    pub fixed_input: RefCell<Vec<Sample>>,
    /// `"update"` and `"fixed"` in the order they were called.
    pub order: RefCell<Vec<&'static str>>,
}

/// A scene that logs its lifecycle and counts its callbacks.
pub struct Probe {
    name: &'static str,
    log: Log,
    stats: Rc<Stats>,
    persistent: bool,
    unfinished: Option<Rc<Cell<bool>>>,
}

impl Probe {
    pub fn new(name: &'static str, log: &Log) -> (Self, Rc<Stats>) {
        let stats = Rc::new(Stats::default());
        (
            Self {
                name,
                log: Rc::clone(log),
                stats: Rc::clone(&stats),
                persistent: false,
                unfinished: None,
            },
            stats,
        )
    }
    /// The scene is kept when it is left, to be restored later.
    pub fn kept(mut self) -> Self {
        self.persistent = true;
        self
    }
    /// While `flag` is set the scene reports itself unfinished each time it draws.
    pub fn unfinished_while(mut self, flag: &Rc<Cell<bool>>) -> Self {
        self.unfinished = Some(Rc::clone(flag));
        self
    }
    fn note(&self, what: &str) {
        self.log.borrow_mut().push(format!("{}:{what}", self.name));
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.stats.drops.set(self.stats.drops.get() + 1);
        self.note("drop");
    }
}

impl Scene for Probe {
    fn persistent(&self) -> bool {
        self.persistent
    }
    fn initialize(&mut self, _: &mut SceneContext<'_>) {
        self.note("initialize");
    }
    fn on_shown(&mut self, _: &mut SceneContext<'_>) {
        self.note("shown");
    }
    fn on_suspended(&mut self, _: &mut SceneContext<'_>) {
        self.note("suspended");
    }
    fn on_resumed(&mut self, _: &mut SceneContext<'_>) {
        self.note("resumed");
    }
    fn on_left(&mut self, _: &mut SceneContext<'_>) {
        self.note("left");
    }
    fn on_returned(&mut self, _: &mut SceneContext<'_>) {
        self.note("returned");
    }
    fn update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        let s = &self.stats;
        s.updates.set(s.updates.get() + 1);
        s.time.set(c.time);
        s.update_dt.borrow_mut().push(dt);
        s.update_input.borrow_mut().push(Sample::of(c.input));
        s.order.borrow_mut().push("update");
    }
    fn fixed_update(&mut self, c: &mut SceneContext<'_>, dt: f32) {
        let s = &self.stats;
        s.fixed.set(s.fixed.get() + 1);
        s.fixed_dt.borrow_mut().push(dt);
        s.fixed_input.borrow_mut().push(Sample::of(c.input));
        s.order.borrow_mut().push("fixed");
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, frame: &mut Frame) {
        let s = &self.stats;
        s.draws.set(s.draws.get() + 1);
        s.draw_dt.borrow_mut().push(frame.dt);
        s.draw_alpha.borrow_mut().push(frame.interpolation);
        if self.unfinished.as_ref().is_some_and(|f| f.get()) {
            c.commands.report_unfinished();
        }
    }
}

/// A world component that records the x it is drawn at, which is the interpolated pose.
pub struct Tracer(pub Rc<RefCell<Vec<f32>>>);
impl Component for Tracer {
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        self.0.borrow_mut().push(ctx.transform.position.x);
    }
}

/// A 2D app with one entity that moves `step` along x in every fixed step.
pub struct Mover {
    pub step: f32,
    pub seen: Rc<RefCell<Vec<f32>>>,
    pub fixed_calls: Rc<Cell<u32>>,
    id: Option<EntityId>,
}

impl Mover {
    pub fn new(step: f32, seen: &Rc<RefCell<Vec<f32>>>, fixed_calls: &Rc<Cell<u32>>) -> Self {
        Self {
            step,
            seen: Rc::clone(seen),
            fixed_calls: Rc::clone(fixed_calls),
            id: None,
        }
    }
}

impl Scene2DApp for Mover {
    fn init(&mut self, ctx: &mut Scene2DContext<'_>) {
        let id = ctx.world.spawn("mover");
        ctx.world.add(id, Tracer(Rc::clone(&self.seen)));
        self.id = Some(id);
    }
    fn fixed_update(&mut self, ctx: &mut Scene2DContext<'_>, _dt: f32) {
        self.fixed_calls.set(self.fixed_calls.get() + 1);
        if let Some(e) = self.id.and_then(|id| ctx.world.entity_mut(id)) {
            e.transform_mut().position.x += self.step;
        }
    }
    fn render_ui(&mut self, _ctx: &mut Scene2DContext<'_>, _frame: &mut Frame) {}
}
