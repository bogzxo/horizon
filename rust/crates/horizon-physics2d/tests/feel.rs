//! How characters and riders moved with the solver this crate had before rapier, tick by tick.
//!
//! `feel/recorded.txt` holds what that solver did. `FEEL_RECORD=<file>` writes what this one does instead of
//! comparing. The workloads at the end only print times: run them in a release build with `--ignored`.
#[path = "reference_2d/common.rs"]
mod common;

use std::{collections::BTreeMap, fmt::Write, time::Instant};

use common::*;
use glam::Vec2;
use horizon_physics2d::{
    BodyHandle, BodyKind, CharacterController2D, CharacterEvent2D, ColliderRole, ColliderShape, PhysicsWorld,
};

const GRAVITY: Vec2 = Vec2::new(0.0, -620.0);
const RECORDED: &str = include_str!("feel/recorded.txt");

/// Position and speed of what the scene is about, for every tick, and the numbers a player would notice.
#[derive(Default)]
struct Trace {
    ticks: Vec<[f32; 4]>,
    numbers: Vec<(&'static str, f32)>,
}

impl Trace {
    fn see(&mut self, world: &PhysicsWorld, body: BodyHandle) {
        let (p, v) = (position(world, body), velocity(world, body));
        self.ticks.push([p.x, p.y, v.x, v.y]);
    }
    fn number(&mut self, name: &'static str, value: f32) {
        self.numbers.push((name, value));
    }
}

fn block(world: &mut PhysicsWorld, min: Vec2, size: Vec2) -> BodyHandle {
    let body = create(world, BodyKind::Static, min);
    rect(world, body, Vec2::ZERO, size);
    body
}

fn street() -> PhysicsWorld {
    let mut world = world_with_gravity(GRAVITY);
    block(&mut world, Vec2::new(-500.0, -50.0), Vec2::new(1000.0, 50.0));
    block(&mut world, Vec2::new(200.0, 0.0), Vec2::new(50.0, 200.0));
    world
}

/// Out of the air, a run, a held jump on the run, a stop, a short hop, and on into the wall.
fn run_and_jump(hz: f32) -> Trace {
    let (dt, mut world, mut trace) = (1.0 / hz, street(), Trace::default());
    let mut hero = CharacterController2D::new(&mut world, Vec2::new(-150.0, 30.0), Vec2::splat(10.0), false);
    let (mut top, mut hop, mut fastest, mut landed) = (0.0f32, 0.0f32, 0.0f32, vec![]);
    for tick in 0..(6.0 * hz) as usize {
        let time = tick as f32 / hz;
        hero.move_input.x = if (0.5..2.5).contains(&time) || time > 4.0 { 1.0 } else { 0.0 };
        hero.holding_jump = time < 3.05;
        if [1.5, 3.0].iter().any(|t| tick == (t * hz) as usize) {
            hero.jump();
        }
        hero.update(&mut world, dt);
        world.step(dt);
        for event in hero.drain_events() {
            if let CharacterEvent2D::Landed { fall_speed } = event {
                landed.push((tick as f32, fall_speed));
            }
        }
        let y = position(&world, hero.body).y;
        if (1.5..3.0).contains(&time) { top = top.max(y) }
        if (3.0..4.0).contains(&time) { hop = hop.max(y) }
        fastest = fastest.max(velocity(&world, hero.body).x);
        trace.see(&world, hero.body);
    }
    trace.number("jump height", top);
    trace.number("short hop height", hop);
    trace.number("run speed", fastest);
    trace.number("landings", landed.len() as f32);
    for (tick, speed) in landed {
        trace.number("landed at tick", tick);
        trace.number("landed with speed", speed);
    }
    trace.number("stands at y", position(&world, hero.body).y);
    trace.number("stops at the wall at x", position(&world, hero.body).x);
    trace
}

/// Along a floor of separate tiles, up through a one way platform, off it again by dropping through.
fn tiles_and_platform(hz: f32) -> Trace {
    let (dt, mut world, mut trace) = (1.0 / hz, world_with_gravity(GRAVITY), Trace::default());
    for i in -20..40 {
        block(&mut world, Vec2::new(i as f32 * 16.0, -16.0), Vec2::splat(16.0));
    }
    let deck = create(&mut world, BodyKind::Static, Vec2::new(60.0, 20.0));
    one_way_rect(&mut world, deck, Vec2::ZERO, Vec2::new(200.0, 8.0));
    let mut hero = CharacterController2D::new(&mut world, Vec2::ZERO, Vec2::new(12.0, 20.0), false);
    for tick in 0..(4.0 * hz) as usize {
        let time = tick as f32 / hz;
        hero.move_input.x = if time < 1.6 { 1.0 } else { 0.0 };
        if tick == (0.8 * hz) as usize {
            hero.jump();
        }
        set_passes_one_way(&mut world, hero.body, (2.5..2.7).contains(&time));
        hero.update(&mut world, dt);
        world.step(dt);
        if tick == (2.4 * hz) as usize {
            trace.number("stands on the platform at y", position(&world, hero.body).y);
        }
        trace.see(&world, hero.body);
    }
    trace.number("dropped to y", position(&world, hero.body).y);
    trace
}

/// Somebody or a crate on a platform that goes sideways, up and down.
fn ride(hz: f32, one_way: bool, character: bool, speed: Vec2) -> Trace {
    let (dt, mut world, mut trace) = (1.0 / hz, world_with_gravity(GRAVITY), Trace::default());
    let platform = create(&mut world, BodyKind::Kinematic, Vec2::new(-50.0, -10.0));
    let size = Vec2::new(100.0, 10.0);
    if one_way {
        one_way_rect(&mut world, platform, Vec2::ZERO, size);
    } else {
        rect(&mut world, platform, Vec2::ZERO, size);
    }
    let mut hero = character
        .then(|| CharacterController2D::new(&mut world, Vec2::ZERO, Vec2::splat(10.0), false));
    let body = hero.as_ref().map_or_else(
        || {
            let body = create(&mut world, BodyKind::Dynamic, Vec2::ZERO);
            rect(&mut world, body, Vec2::ZERO, Vec2::splat(10.0));
            body
        },
        |hero| hero.body,
    );
    let mut off = 0.0f32;
    let start = position(&world, body) - position(&world, platform);
    for tick in 0..(3.0 * hz) as usize {
        let time = tick as f32 / hz;
        set_velocity(&mut world, platform, if time < 1.5 { speed } else { -speed });
        if let Some(hero) = &mut hero {
            hero.update(&mut world, dt);
        }
        world.step(dt);
        let slip = position(&world, body) - position(&world, platform) - start;
        off = off.max(slip.length());
        trace.see(&world, body);
    }
    trace.number("most slip", off);
    trace
}

/// Up and over a slope, from both sides.
fn slope(hz: f32) -> Trace {
    let (dt, mut world, mut trace) = (1.0 / hz, street(), Trace::default());
    let hill = create(&mut world, BodyKind::Static, Vec2::new(20.0, 0.0));
    let shape = ColliderShape::slope(Vec2::ZERO, 80.0, 30.0, true);
    world.add_collider(hill, shape, ColliderRole::Solid, "", false).unwrap();
    let mut hero = CharacterController2D::new(&mut world, Vec2::new(-20.0, 0.0), Vec2::splat(10.0), false);
    let mut top = 0.0f32;
    for tick in 0..(5.0 * hz) as usize {
        hero.move_input.x = if tick < (2.5 * hz) as usize { 1.0 } else { -1.0 };
        hero.update(&mut world, dt);
        world.step(dt);
        top = top.max(position(&world, hero.body).y);
        trace.see(&world, hero.body);
    }
    trace.number("highest on the slope", top);
    trace
}

/// Seen from above: on a slant along walls, around a corner and into a round pillar.
fn from_above(hz: f32) -> Trace {
    let (dt, mut world, mut trace) = (1.0 / hz, PhysicsWorld::new(), Trace::default());
    block(&mut world, Vec2::new(-100.0, 60.0), Vec2::new(160.0, 20.0));
    block(&mut world, Vec2::new(100.0, -100.0), Vec2::new(20.0, 300.0));
    let pillar = create(&mut world, BodyKind::Static, Vec2::new(-60.0, 0.0));
    circle(&mut world, pillar, Vec2::ZERO, 15.0, "");
    let mut hero = CharacterController2D::new(&mut world, Vec2::ZERO, Vec2::splat(16.0), true);
    for tick in 0..(5.0 * hz) as usize {
        let time = tick as f32 / hz;
        hero.move_input = match time {
            t if t < 2.0 => Vec2::new(1.0, 1.0),
            t if t < 3.0 => Vec2::new(-1.0, -1.0),
            _ => Vec2::new(-1.0, -0.05),
        };
        hero.update(&mut world, dt);
        world.step(dt);
        trace.see(&world, hero.body);
    }
    trace
}

/// The old solver lost whoever rode a platform up, so there is nothing to compare these scenes with.
fn up_or_down(name: &str) -> bool {
    name.contains("riding up") || name.contains("riding down")
}

fn scenes() -> Vec<(String, Trace)> {
    let mut all = vec![];
    for hz in [60.0, 120.0] {
        let mut add = |name: &str, trace| all.push((format!("{name}, {hz} Hz"), trace));
        add("run and jump", run_and_jump(hz));
        add("tiles and platform", tiles_and_platform(hz));
        for (way, speed) in [("sideways", Vec2::new(60.0, 0.0)), ("up", Vec2::new(0.0, 40.0)), ("down", Vec2::new(0.0, -40.0))] {
            for one_way in [false, true] {
                let deck = if one_way { "one way" } else { "solid" };
                add(&format!("character riding {way} on {deck}"), ride(hz, one_way, true, speed));
                add(&format!("crate riding {way} on {deck}"), ride(hz, one_way, false, speed));
            }
        }
        add("slope", slope(hz));
        add("from above", from_above(hz));
    }
    all
}

/// One scene a paragraph: its name, its numbers, and a line for every tick.
fn write(scenes: &[(String, Trace)]) -> String {
    let mut out = String::new();
    for (name, trace) in scenes.iter().filter(|(name, _)| !up_or_down(name)) {
        writeln!(out, "# {name}").unwrap();
        for (what, value) in &trace.numbers {
            writeln!(out, "{what} = {value}").unwrap();
        }
        for [x, y, vx, vy] in &trace.ticks {
            writeln!(out, "{x} {y} {vx} {vy}").unwrap();
        }
    }
    out
}

type Recorded = (Vec<(String, f32)>, Vec<[f32; 4]>);

fn read(text: &str) -> BTreeMap<String, Recorded> {
    let mut scenes = BTreeMap::<String, Recorded>::new();
    let mut name = String::new();
    for line in text.lines() {
        if let Some(new) = line.strip_prefix("# ") {
            name = new.into();
            continue;
        }
        let scene = scenes.entry(name.clone()).or_default();
        if let Some((what, value)) = line.split_once(" = ") {
            scene.0.push((what.into(), value.parse().unwrap()));
        } else {
            let values: Vec<f32> = line.split(' ').map(|v| v.parse().unwrap()).collect();
            scene.1.push(values.try_into().unwrap());
        }
    }
    scenes
}

/// The most a character and a crate may slide or hop on a platform that goes up or down. A crate leaves a
/// platform that turns down faster than gravity takes it, for a moment.
const SLIP: (f32, f32) = (0.01, 1.0);

/// Units, and units a second. A character is 10 units wide.
const FAR: f32 = 0.1;
const FAST: f32 = 1.0;

#[test]
fn characters_and_riders_move_as_before() {
    let scenes = scenes();
    if let Ok(file) = std::env::var("FEEL_RECORD") {
        std::fs::write(file, write(&scenes)).unwrap();
        return;
    }
    let recorded = read(RECORDED);
    assert_eq!(recorded.len(), scenes.iter().filter(|(name, _)| !up_or_down(name)).count());
    let mut wrong = 0;
    for (name, trace) in &scenes {
        if up_or_down(name) {
            let (_, slip) = trace.numbers[0];
            println!("{name}: slips by at most {slip:.4}");
            wrong += usize::from(slip > if name.starts_with("character") { SLIP.0 } else { SLIP.1 });
            continue;
        }
        let (numbers, ticks) = &recorded[name];
        assert_eq!(ticks.len(), trace.ticks.len());
        let (mut far, mut fast) = ((0.0f32, 0), (0.0f32, 0));
        for (i, (a, b)) in ticks.iter().zip(&trace.ticks).enumerate() {
            let place = (a[0] - b[0]).abs().max((a[1] - b[1]).abs());
            let speed = (a[2] - b[2]).abs().max((a[3] - b[3]).abs());
            if place > far.0 { far = (place, i) }
            if speed > fast.0 { fast = (speed, i) }
        }
        println!("{name}: off by at most {:.4} at tick {}, speed by {:.3} at tick {}", far.0, far.1, fast.0, fast.1);
        for ((what, was), (_, is)) in numbers.iter().zip(&trace.numbers) {
            if was != is {
                println!("    {what}: was {was}, is {is}");
            }
        }
        wrong += usize::from(far.0 > FAR || fast.0 > FAST || numbers.len() != trace.numbers.len());
    }
    assert_eq!(wrong, 0, "scenes that differ");
}

/// Time of a step, as the middle one of all steps, and the slowest twentieth.
fn time(name: &str, ticks: usize, mut step: impl FnMut(usize)) {
    let mut rounds = vec![];
    for tick in 0..ticks {
        let began = Instant::now();
        step(tick);
        rounds.push(began.elapsed().as_secs_f64() * 1e6);
    }
    rounds.sort_by(f64::total_cmp);
    let sum: f64 = rounds.iter().sum();
    println!("{name}: middle {:.1} us, 95% {:.1} us, average {:.1} us", rounds[ticks / 2], rounds[ticks * 19 / 20], sum / ticks as f64);
}

/// A level of `tiles` tiles in floors with gaps, platforms that move, crates that fall on it and characters
/// that run and jump.
fn level(name: &str, tiles: usize, platforms: usize, crates: usize, characters: usize) {
    const DT: f32 = 1.0 / 60.0;
    let mut world = world_with_gravity(GRAVITY);
    let wide = 200usize;
    for i in 0..tiles {
        let (x, row) = (i % wide, i / wide);
        if x % 23 != 22 {
            block(&mut world, Vec2::new(x as f32 * 16.0, row as f32 * -96.0 - 16.0), Vec2::splat(16.0));
        }
    }
    let rows = tiles.div_ceil(wide);
    let width = tiles.min(wide) as f32 * 16.0;
    block(&mut world, Vec2::new(-1000.0, rows as f32 * -96.0 - 100.0), Vec2::new(width + 2000.0, 50.0));
    let place = |i: usize, of: usize| Vec2::new((i as f32 + 0.5) / of as f32 * width, (i % rows) as f32 * -96.0);
    let movers: Vec<_> = (0..platforms)
        .map(|i| {
            let body = create(&mut world, BodyKind::Kinematic, place(i, platforms) + Vec2::new(0.0, 30.0));
            one_way_rect(&mut world, body, Vec2::ZERO, Vec2::new(48.0, 8.0));
            body
        })
        .collect();
    for i in 0..crates {
        let body = create(&mut world, BodyKind::Dynamic, place(i, crates) + Vec2::new(0.0, 45.0));
        if i % 3 == 0 {
            circle(&mut world, body, Vec2::splat(5.0), 5.0, "");
        } else {
            rect(&mut world, body, Vec2::ZERO, Vec2::splat(10.0));
        }
    }
    let mut heroes: Vec<_> = (0..characters)
        .map(|i| CharacterController2D::new(&mut world, place(i, characters) + Vec2::new(3.0, 20.0), Vec2::new(12.0, 20.0), false))
        .collect();
    time(name, 600, |tick| {
        for (i, &body) in movers.iter().enumerate() {
            let way = if (tick + i * 7) / 90 % 2 == 0 { 40.0 } else { -40.0 };
            set_velocity(&mut world, body, Vec2::new(way, 0.0));
        }
        for (i, hero) in heroes.iter_mut().enumerate() {
            hero.move_input.x = if (tick + i * 13) / 120 % 2 == 0 { 1.0 } else { -1.0 };
            if (tick + i * 11) % 75 == 0 {
                hero.jump();
            }
            hero.update(&mut world, DT);
        }
        world.step(DT);
    });
}

#[test]
#[ignore = "workload: --release -- --ignored --nocapture --test-threads 1"]
fn small_scene() {
    for _ in 0..3 {
        level("small, 60 tiles, 2 platforms, 10 crates, 1 character", 60, 2, 10, 1);
    }
}

#[test]
#[ignore = "workload: --release -- --ignored --nocapture --test-threads 1"]
fn large_scene() {
    for _ in 0..3 {
        level("large, 2000 tiles, 40 platforms, 400 crates, 50 characters", 2000, 40, 400, 50);
    }
}
