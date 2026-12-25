//! Two worlds live the same random life. In one a pass goes only to those who have a turn, in the other over everything.
//! Nobody may be able to tell them apart.

use super::rounds::HOLD;
use super::*;

/// xorshift64*
#[derive(Clone)]
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % end
    }
}

#[derive(Default)]
struct Log(Vec<String>);

/// Has nothing of its own but its number.
struct Still(u8);
impl Component for Still {
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        resources.get_or_default::<Log>().0.push(format!("{owner:?} still {} is on: {active}", self.0));
    }
}

/// Moves itself in every step.
struct Walker(u8);
impl Component for Walker {
    fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
        match ctx.transform3d.as_deref_mut() {
            Some(pose) => pose.position.x += 0.1,
            None => ctx.transform.position.x += 0.1,
        }
        let seen = format!("{:?} walks {:?} {:?}", ctx.entity, ctx.world_transform(), ctx.world_matrix());
        ctx.resources.get_or_default::<Log>().0.push(seen);
    }
    fn active_changed(&mut self, owner: EntityId, resources: &mut Resources, active: bool) {
        resources.get_or_default::<Log>().0.push(format!("{owner:?} walker {} is on: {active}", self.0));
    }
}

/// Changes nothing, and says what it sees.
struct Watcher;
impl Component for Watcher {
    fn update(&mut self, ctx: &mut Context<'_>, _: f32) {
        let seen = format!("{:?} sees {:?} {:?}", ctx.entity, ctx.world_transform(), ctx.parent_transform());
        ctx.resources.get_or_default::<Log>().0.push(seen);
    }
    fn draw(&self, ctx: &mut DrawContext<'_>) {
        let line = format!("{:?} at {:?}", ctx.entity, ctx.transform);
        ctx.frame.downcast_mut::<Vec<String>>().unwrap().push(line);
    }
    fn stays_as_it_is(&self) -> bool {
        true
    }
    fn capture(&self, ctx: &CaptureContext<'_>) -> Option<Captured> {
        let seen = format!("{:?} was at {:?}", ctx.entity, ctx.transform);
        Some(Captured::new(move |ctx| {
            let line = format!("{seen}, at {:?}", ctx.transform);
            ctx.frame.downcast_mut::<Vec<String>>().unwrap().push(line);
        }))
    }
}

/// Lets others do something in the middle of a pass.
struct Meddler(Random);
impl Component for Meddler {
    fn update(&mut self, ctx: &mut Context<'_>, _: f32) {
        if self.0.below(4) == 0 {
            let mut random = self.0.clone();
            ctx.commands.defer(move |world| change(world, &mut random));
        }
        self.0.below(2);
    }
    fn fixed_update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.update(ctx, dt);
    }
}

/// Passes its turn on to a component that does nothing with it, and does something itself.
struct Wrapper(Still, u8);
impl Component for Wrapper {
    fn update(&mut self, ctx: &mut Context<'_>, dt: f32) {
        self.1 = self.1.wrapping_add(1);
        self.0.update(ctx, dt);
    }
}

fn change(world: &mut World, random: &mut Random) {
    let alive: Vec<_> = world.iter().map(|(id, _)| id).collect();
    let one = alive.get(random.below(alive.len().max(1))).copied();
    let other = alive.get(random.below(alive.len().max(1))).copied().filter(|_| random.below(4) != 0);
    let what = random.below(20);
    let Some(id) = one.filter(|_| what > 2 || (what > 0 && alive.len() > 60)) else {
        let id = world.spawn("one");
        if random.below(3) == 0 {
            world.set_spatial(id, Spatial::D3(Transform3D::default()));
        }
        _ = world.set_parent(id, other);
        return;
    };
    let components: Vec<_> = world.entity(id).unwrap().component_ids().collect();
    let part = components.get(random.below(components.len().max(1))).copied();
    let number = random.below(3) as f32;
    match what {
        0..=3 => match random.below(8) {
            0 | 1 => _ = world.add(id, Still(number as u8)),
            2 => _ = world.add(id, Walker(number as u8)),
            3 => _ = world.add(id, Watcher),
            4..=6 => _ = world.add(id, Meddler(Random(random.0 | 1))),
            _ => _ = world.add(id, Wrapper(Still(9), 0)),
        },
        4 => _ = world.set_parent(id, other),
        5 | 6 => match world.entity_mut(id).unwrap().transform3d_mut() {
            Some(pose) => pose.position.y = number - 1.0,
            None => world.transform_mut(id).unwrap().position.y = number - 1.0,
        },
        7 => {
            let pose = world.transform_mut(id).unwrap();
            (pose.rotation, pose.inherit_parent) = (number * 30.0, random.below(5) != 0);
        }
        // -0 is another number than 0 for whoever is below.
        8 => world.transform_mut(id).unwrap().position = Vec2::new(-0.0, 0.0),
        9 => _ = world.set_world_position(id, Vec2::splat(number)),
        10 => _ = world.set_entity_enabled(id, number > 0.5),
        // Nobody is told of these two before the next pass.
        11 => world.entity_mut(id).unwrap().enabled ^= true,
        12 => world.entity_mut(id).unwrap().visible ^= true,
        13 => _ = part.map(|part| world.set_enabled(part, number > 0.5)),
        14 => _ = part.map(|part| world.remove(part)),
        15 => _ = part.zip(other).map(|(part, other)| world.move_component(part, other)),
        16 => _ = world.reorder_child(id, random.below(3)),
        17 => _ = world.set_spatial(id, [Spatial::None, Spatial::D2(Transform2D::at(Vec2::ONE))][random.below(2)]),
        18 => _ = world.snap(id),
        _ => _ = world.destroy(id),
    }
}

fn codecs() -> SnapshotCodecs {
    let mut codecs = SnapshotCodecs::default();
    codecs.component("still", |c: &Still| Ok(vec![c.0]), |b| Ok(Still(b[0]))).unwrap();
    codecs.component("walker", |c: &Walker| Ok(vec![c.0]), |b| Ok(Walker(b[0]))).unwrap();
    codecs.component("watcher", |_: &Watcher| Ok(vec![]), |_| Ok(Watcher)).unwrap();
    codecs.component("wrapper", |c: &Wrapper| Ok(vec![c.0.0, c.1]), |b| Ok(Wrapper(Still(b[0]), b[1]))).unwrap();
    let meddler = |b: &[u8]| Ok(Meddler(Random(u64::from_le_bytes(b.try_into().map_err(|_| "length")?))));
    codecs.component("meddler", |c: &Meddler| Ok(c.0.0.to_le_bytes().to_vec()), meddler).unwrap();
    codecs.host_resource::<Log>();
    codecs
}

/// What a snapshot has of a world, to be read by people.
fn describe(world: &World) -> Vec<String> {
    let head = format!(
        "pass {}, next {}, order {}, free {:?}",
        world.pass,
        world.next,
        world.order_dirty || world.captured,
        world.free
    );
    let slots = world.slots.iter().enumerate().map(|(slot, s)| {
        let entity = s.entity.as_ref().map(|e| {
            let parts: Vec<_> =
                e.components.iter().map(|b| (b.id.sequence, b.enabled, b.initialized, b.active)).collect();
            let on = (e.enabled, e.visible, e.active, e.shown);
            // In 3D the pose in 2D is of no use, and a snapshot leaves it out.
            let resolved = e.transform3d().is_none().then_some(e.resolved);
            format!(
                "{:?} is {resolved:?}, on {on:?}, below {:?}, over {:?}, {parts:?}",
                e.spatial(),
                e.parent,
                e.children
            )
        });
        format!("slot {slot}.{}: from {:?} to {:?}, {entity:?}", s.generation, s.prev, s.curr)
    });
    std::iter::once(head).chain(slots).collect()
}

fn assert_same(what: &str, seed: u64, step: usize, quick: &[String], thorough: &[String]) {
    let other = quick.iter().zip(thorough).filter(|(quick, thorough)| quick != thorough);
    let other: String = other.map(|(quick, thorough)| format!("\n   quick: {quick}\nthorough: {thorough}")).collect();
    assert!(other.is_empty(), "{what}, seed {seed}, step {step}{other}");
    assert_eq!(quick.len(), thorough.len(), "{what}, seed {seed}, step {step}");
}

#[test]
fn a_pass_leaves_nobody_out_who_has_a_turn() {
    let codecs = codecs();
    let steps = if cfg!(debug_assertions) { 1_500 } else { 10_000 };
    for seed in 1..=8 {
        let mut worlds = [false, true].map(|thorough| {
            let mut world = World::new();
            world.identity = WorldIdentity(0x2d);
            world.thorough = thorough;
            world
        });
        let mut random = Random(0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed));
        let mut kept = None;
        let mut watchers = Holders::<Watcher>::default();
        for step in 0..steps {
            let now = random.clone();
            let looks = worlds.each_mut().map(|world| {
                random = now.clone();
                // Now and then nothing happens for a while, until all has come to rest.
                if step / 30 % 3 != 2 {
                    (0..random.below(4)).for_each(|_| change(world, &mut random));
                }
                let mut frame = Vec::<String>::new();
                for _ in 0..random.below(4) {
                    match random.below(5) {
                        0 => world.update(0.1),
                        1 => world.fixed_update(0.1),
                        2 => world.capture_transforms(),
                        3 => world.draw_interpolated(&mut frame, 0.3),
                        _ => {
                            // Who has nothing to draw can be left out, and nobody sees it.
                            let mut short = Vec::<String>::new();
                            world.hold_drawn().draw(&Resources::default(), &mut short, 0.3);
                            let at = frame.len();
                            world.hold_frame().draw(&Resources::default(), &mut frame, 0.3);
                            assert_eq!(short, frame[at..], "seed {seed}, step {step}");
                        }
                    }
                }
                if random.below(3) == 0 {
                    // As a game does it.
                    world.update(0.1);
                    world.fixed_update(0.1);
                    world.capture_transforms();
                    world.draw_interpolated(&mut frame, 0.6);
                }
                let log = std::mem::take(&mut world.resources.get_or_default::<Log>().0);
                let blended: Vec<_> = world
                    .iter()
                    .map(|(id, _)| (id, world.interpolated_matrix(id, 0.3)))
                    .map(|m| format!("{m:?}"))
                    .collect();
                (world.snapshot(&codecs).unwrap(), log, frame, blended, describe(world))
            });
            if random.below(3) == 0 {
                let known: Vec<_> = watchers.find(&worlds[0]).map(|(id, _)| id).collect();
                let has = |id: &EntityId| worlds[0].get::<Watcher>(*id).is_some();
                let there: Vec<_> = worlds[0].iter().map(|(id, _)| id).filter(has).collect();
                assert_eq!(known, there, "who has a watcher, seed {seed}, step {step}");
            }
            let [quick, thorough] = looks;
            assert_same("what the components saw", seed, step, &quick.1, &thorough.1);
            assert_same("what was drawn", seed, step, &quick.2, &thorough.2);
            assert_same("matrices between two ticks", seed, step, &quick.3, &thorough.3);
            assert_same("the state", seed, step, &quick.4, &thorough.4);
            assert!(quick.0.as_bytes() == thorough.0.as_bytes(), "the snapshot, seed {seed}, step {step}");
            // One of them goes back in time, the other stays: a world is the same after it went back to where it is.
            match random.below(40) {
                0 => {
                    worlds[random.below(2)].restore(&quick.0, &codecs).unwrap();
                    // A snapshot doesn't have where a 3D entity was at the last two captures, so neither world has it now.
                    for world in &mut worlds {
                        world.roots().to_vec().into_iter().for_each(|id| _ = world.snap(id));
                        // Nor the pose in 2D of one in 3D, which shows for a moment when it leaves 3D.
                        let in_3d = world.iter().filter(|(_, entity)| entity.transform3d().is_some());
                        for id in in_3d.map(|(id, _)| id).collect::<Vec<_>>() {
                            world.entity_mut(id).unwrap().resolved = Transform2D::default();
                        }
                        // A snapshot says that the order has to be made again, which is so after going back.
                        world.prepare();
                    }
                }
                1 => kept = Some(quick.0),
                2 if kept.is_some() => {
                    worlds.iter_mut().for_each(|world| world.restore(kept.as_ref().unwrap(), &codecs).unwrap());
                }
                _ => {}
            }
        }
    }
}

#[test]
fn a_world_says_whether_somebody_came_or_went() {
    let (mut world, codecs) = (World::new(), codecs());
    let empty = world.population();
    assert_ne!(empty, Population::default());
    assert_ne!(empty, World::new().population());
    let id = world.spawn("one");
    let one = world.population();
    assert_ne!(one, empty);
    world.transform_mut(id).unwrap().position.x = 1.0;
    world.fixed_update(0.1);
    assert_eq!(world.population(), one);
    let kept = world.snapshot(&codecs).unwrap();
    world.restore(&kept, &codecs).unwrap();
    let back = world.population();
    assert_ne!(back, one);
    world.destroy(id);
    assert_ne!(world.population(), back);
}

/// Counted and not timed, because a number is the same on every computer.
#[test]
fn who_stands_still_has_no_turn() {
    let mut world = World::new();
    let root = world.spawn("root");
    let things: Vec<_> = (0..1_000)
        .map(|i| {
            let id = world.spawn_child(root, "thing").unwrap();
            let pose =
                if i % 2 == 0 { Spatial::D2(Transform2D::default()) } else { Spatial::D3(Transform3D::default()) };
            world.set_spatial(id, pose);
            world.add(id, Still(0)).unwrap();
            id
        })
        .collect();
    let turns = |world: &World| {
        let count = |why| std::iter::successors(world.rounds.next(0, why), |at| world.rounds.next(at + 1, why)).count();
        [UPDATE, FIXED, CAPTURE, DRAW, HOLD].map(count)
    };
    let tick = |world: &mut World| {
        world.update(0.1);
        world.fixed_update(0.1);
        world.capture_transforms();
        world.draw_interpolated(&mut (), 0.5);
        world.hold_drawn();
    };
    (0..3).for_each(|_| tick(&mut world));
    assert_eq!(turns(&world), [0; 5]);
    world.add(things[7], Walker(0)).unwrap();
    world.transform_mut(things[8]).unwrap().position.x = 1.0;
    (0..3).for_each(|_| tick(&mut world));
    assert_eq!(turns(&world), [0, 1, 1, 0, 0]);
    // With the root all that is in 2D and below it goes to another place.
    world.transform_mut(root).unwrap().position.x = 1.0;
    world.fixed_update(0.1);
    assert_eq!(turns(&world)[2], 1_001);
    (0..3).for_each(|_| tick(&mut world));
    assert_eq!(turns(&world), [0, 1, 1, 0, 0]);
}

/// Scripts keep the values of components and only read them again when the world says that something has changed.
#[test]
fn who_only_looks_after_a_change_is_never_behind() {
    struct Counter {
        value: u32,
        counts: bool,
    }
    impl Component for Counter {
        fn fixed_update(&mut self, _: &mut Context<'_>, _: f32) {
            self.value += u32::from(self.counts);
        }
    }
    let mut world = World::new();
    let id = world.spawn("one");
    let part = world.add(id, Counter { value: 0, counts: false }).unwrap();
    let (mut number, mut seen, mut by_number, mut by_list) = (None, SeenChanges::default(), 0, 0);
    for tick in 0..40 {
        // It counts by itself for a while, then somebody else sets it, and then nobody does anything.
        match tick % 10 {
            0 => world.component_mut::<Counter>(part).unwrap().counts = true,
            4 => world.component_mut::<Counter>(part).unwrap().counts = false,
            7 => world.component_mut::<Counter>(part).unwrap().value += 100,
            _ => {}
        }
        world.fixed_update(0.1);
        world.capture_transforms();
        let value = world.component::<Counter>(part).unwrap().value;
        if number != world.changed(id) {
            (number, by_number) = (world.changed(id), value);
        }
        if world.changes_since(&mut seen).is_none_or(|mut slots| slots.any(|slot| slot == id.index())) {
            by_list = value;
        }
        assert_eq!((by_number, by_list), (value, value), "tick {tick}");
    }
}

/// Who comes later in a pass sees at once what a command changed above them, also when that one has had its turn.
#[test]
fn a_command_reaches_who_is_below_in_the_same_pass() {
    struct Pushes(EntityId, u32);
    impl Component for Pushes {
        fn update(&mut self, ctx: &mut Context<'_>, _: f32) {
            let above = self.0;
            self.1 += 1;
            // After a rest, or everybody would still have a turn because of the last time.
            if self.1 % 4 != 0 {
                return;
            }
            ctx.commands.defer(move |world| {
                world.transform_mut(above).unwrap().position.x += 1.0;
                world.entity_mut(above).unwrap().visible ^= true;
            });
        }
    }
    let after = [false, true].map(|thorough| {
        let mut world = World::new();
        world.identity = WorldIdentity(0x2d);
        world.thorough = thorough;
        let root = world.spawn("root");
        let below = world.spawn_child(root, "group").unwrap();
        let first = world.spawn_child(below, "pushes").unwrap();
        world.add(first, Pushes(root, 0)).unwrap();
        // One that looks and one that has nothing to do, in 2D as well as without a pose.
        let last = world.spawn_child(below, "looks").unwrap();
        world.add(last, Watcher).unwrap();
        let still = world.spawn_child(last, "stands").unwrap();
        world.set_spatial(still, Spatial::D2(Transform2D::default()));
        (0..12)
            .map(|_| {
                world.update(0.1);
                let seen = std::mem::take(&mut world.resources.get_or_default::<Log>().0);
                (seen, describe(&world))
            })
            .collect::<Vec<_>>()
    });
    let [quick, thorough] = &after;
    for (step, (quick, thorough)) in quick.iter().zip(thorough).enumerate() {
        assert_same("what the components saw", 0, step, &quick.0, &thorough.0);
        assert_same("the state", 0, step, &quick.1, &thorough.1);
    }
}

/// The weather comes before physics, whoever of them is in the scene first.
#[test]
fn everything_has_its_turn_whoever_asks_first() {
    struct Late;
    struct Early;
    struct Latest;
    impl Component for Late {
        fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
            ctx.commands.every_fixed::<Late>(30, |world, _| {
                world.resources.get_or_default::<Log>().0.push("late".into());
                // One that somebody wakes meanwhile waits for the next tick, and nobody has two turns.
                world.commands.every_fixed::<Early>(10, |world, _| world.resources.get_or_default::<Log>().0.push("early".into()));
                world.commands.every_fixed::<Latest>(30, |world, _| world.resources.get_or_default::<Log>().0.push("latest".into()));
            });
            ctx.rest();
        }
    }
    let mut world = World::new();
    let id = world.spawn("one");
    world.add(id, Late).unwrap();
    let mut tick = || {
        world.fixed_update(0.5);
        std::mem::take(&mut world.resources.get_or_default::<Log>().0).join(", ")
    };
    assert_eq!(tick(), "late, latest");
    assert_eq!(tick(), "early, late, latest");
}

/// Physics is wanted in every tick, however many ask for it, and who asks has no turn after that.
#[test]
fn who_asked_for_every_tick_rests() {
    struct Asks;
    impl Component for Asks {
        fn fixed_update(&mut self, ctx: &mut Context<'_>, _: f32) {
            ctx.resources.get_or_default::<Log>().0.push("asks".into());
            ctx.commands.every_fixed::<Asks>(0, |world, dt| {
                world.resources.get_or_default::<Log>().0.push(format!("step of {dt}"));
            });
            ctx.rest();
        }
    }
    let mut codecs = codecs();
    codecs.component("asks", |_: &Asks| Ok(vec![]), |_| Ok(Asks)).unwrap();
    let mut world = World::new();
    for _ in 0..3 {
        let id = world.spawn("one");
        world.add(id, Asks).unwrap();
    }
    let tick = |world: &mut World, dt| {
        world.fixed_update(dt);
        std::mem::take(&mut world.resources.get_or_default::<Log>().0).join(", ")
    };
    assert_eq!(tick(&mut world, 0.5), "asks, asks, asks, step of 0.5");
    assert_eq!(tick(&mut world, 0.25), "step of 0.25");
    // It is nothing that is still to be done, so a snapshot can be taken, and everybody asks again after it.
    let kept = world.snapshot(&codecs).unwrap();
    assert_eq!(tick(&mut world, 0.5), "step of 0.5");
    world.restore(&kept, &codecs).unwrap();
    assert_eq!(tick(&mut world, 0.5), "asks, asks, asks, step of 0.5");
    assert_eq!(tick(&mut world, 0.5), "step of 0.5");
    // Somebody who does it another way in this tick takes its place.
    world.commands.after_fixed::<Asks>(true, |world| {
        world.resources.get_or_default::<Log>().0.push("another way".into());
    });
    assert_eq!(tick(&mut world, 0.5), "another way");
    assert_eq!(tick(&mut world, 0.5), "step of 0.5");
    world.clear();
    assert_eq!(tick(&mut world, 0.5), "");
}
