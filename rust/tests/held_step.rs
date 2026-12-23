//! A script that a debugger stopped holds the fixed step it runs in. The engine draws on, the world, its time
//! and the sound stand still, and one step finishes what was left.
#![cfg(all(feature = "audio", feature = "gameplay"))]

use std::{cell::RefCell, rc::Rc};

use horizon::{
    EngineConfig, GameEngine, Scene, SceneContext,
    scene::{Component, Context},
    sound::{AudioConfig, AudioSystem, GameEngineAudioExt},
};

const STEP: f32 = 1.0 / 60.0;

#[derive(Default)]
struct Seen {
    begun: usize,
    stepped: usize,
    done: usize,
    updated: f32,
    /// The step that is not finished before it was asked for this often.
    stops_in: Option<(usize, usize)>,
    stops_after: Option<usize>,
}
struct Counts(Rc<RefCell<Seen>>);
impl Component for Counts {
    fn fixed_update(&mut self, _: &mut Context<'_>, _: f32) {
        self.0.borrow_mut().stepped += 1;
    }
    fn update(&mut self, _: &mut Context<'_>, dt: f32) {
        self.0.borrow_mut().updated += dt;
    }
}
struct Stage(Rc<RefCell<Seen>>);
impl Scene for Stage {
    fn initialize(&mut self, ctx: &mut SceneContext<'_>) {
        let id = ctx.world.spawn("counts");
        ctx.world.add(id, Counts(self.0.clone()));
    }
    fn interpolates(&self) -> bool {
        true
    }
    fn fixed_update(&mut self, ctx: &mut SceneContext<'_>, _: f32) {
        let mut seen = self.0.borrow_mut();
        let now = seen.stepped;
        match &mut seen.stops_in {
            Some((step, asked)) if *step == now && *asked > 0 => {
                *asked -= 1;
                ctx.commands.hold_step();
            }
            _ => seen.begun += 1,
        }
    }
    fn fixed_step_captured(&mut self, ctx: &mut SceneContext<'_>) {
        let mut seen = self.0.borrow_mut();
        seen.done += 1;
        if seen.stops_after == Some(seen.stepped) {
            ctx.commands.hold_step();
        }
    }
}

fn start(seen: Seen) -> (GameEngine, Rc<RefCell<Seen>>) {
    let mut engine = GameEngine::new(EngineConfig::new("held", 320, 200));
    engine.install_audio(AudioConfig::offline());
    let seen = Rc::new(RefCell::new(seen));
    engine.start(Stage(seen.clone()));
    (engine, seen)
}
fn is_silent(engine: &GameEngine) -> bool {
    engine.resources.get::<AudioSystem>().unwrap().is_paused()
}

#[test]
fn nothing_moves_while_a_step_is_held() {
    let (mut engine, seen) = start(Seen { stops_in: Some((3, 2)), ..Seen::default() });
    for _ in 0..3 {
        engine.tick(STEP * 1.0001);
    }
    assert!(!engine.scenes.is_held() && !is_silent(&engine));
    // Three steps are due at once, and the first of them stops.
    engine.tick(STEP * 3.0);
    assert!(engine.scenes.is_held() && engine.scenes.paused);
    assert_eq!((seen.borrow().begun, seen.borrow().stepped, seen.borrow().done), (3, 3, 3));
    let updated = seen.borrow().updated;
    for _ in 0..20 {
        engine.tick(0.5);
        assert!(is_silent(&engine));
    }
    assert_eq!((seen.borrow().stepped, seen.borrow().updated), (3, updated));

    // It stops once more in the same step.
    engine.scenes.release();
    engine.tick(10.0);
    assert!(engine.scenes.is_held() && engine.scenes.paused);
    assert_eq!(seen.borrow().stepped, 3);

    // However long it stood, one step finishes what was left.
    engine.scenes.release();
    engine.tick(10.0);
    assert!(!engine.scenes.is_held() && !engine.scenes.paused);
    assert_eq!((seen.borrow().begun, seen.borrow().stepped, seen.borrow().done), (4, 4, 4));
    engine.tick(STEP);
    assert_eq!(seen.borrow().stepped, 5);
    assert!(!is_silent(&engine));
}

#[test]
fn a_paused_game_is_paused_again_after_it() {
    let (mut engine, seen) = start(Seen { stops_after: Some(2), ..Seen::default() });
    for expected in 1..=2 {
        engine.scenes.step();
        engine.tick(STEP);
        assert_eq!(seen.borrow().done, expected);
    }
    assert!(engine.scenes.is_held());
    engine.scenes.release();
    engine.tick(STEP);
    assert!(!engine.scenes.is_held() && engine.scenes.paused);
    assert_eq!(seen.borrow().done, 3);
    engine.tick(STEP);
    assert_eq!(seen.borrow().done, 3);
}
