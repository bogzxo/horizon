use std::sync::Arc;

use glam::{Affine3A, Quat, Vec2, Vec3};

use super::*;
use crate::assets2d::standard_snapshot_codecs;
use crate::assets3d::AssetPath;
use crate::components3d::{Poses, provide_rig, somebody_for_tests};
use crate::physics3d::{CharacterBody3D, Collider3D, ColliderShape3D, RigidBody3D};
use crate::render3d::nanite::mesh3d::rig::{Between, Clip, Keys, Track};
use crate::scene::{Spatial, Transform3D};

const TICK: f32 = 1.0 / 60.0;
/// Metres from hip to knee and from knee to ankle, and how far the knee is in front of the two.
const BONE: f32 = 0.4101;
const KNEE: f32 = 0.0244;

/// A clip in which feet that stand go backwards below the hips as fast as somebody goes ahead. The left foot goes up first, and
/// each is in the air for the share `air` of a round, and goes up by `high` metres. That is more than half of it in a run, or its
/// steps would be longer than the legs are and end above the ground.
fn steps(rig: &Rig, name: &str, ahead: f32, (seconds, air, high): (f32, f32, f32)) -> Clip {
    const KEYS: usize = 40;
    let joint = |name: &str| rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap() as u32;
    let times: Vec<f32> = (0..=KEYS).map(|key| seconds * key as f32 / KEYS as f32).collect();
    let mut tracks = vec![];
    let low = Vec3::new(0.0, 87.0, 0.0);
    let hips = Keys { between: Between::Linear, times: times.clone(), values: vec![low; KEYS + 1] };
    tracks.push((joint("Hips"), Track::Translation(hips)));
    let far = ahead * seconds * (1.0 - air) * 0.5;
    for (side, begins) in [("Left", 0.0), ("Right", 0.5)] {
        let mut turns = [vec![], vec![], vec![]];
        for key in 0..=KEYS {
            // The left one is highest after a quarter.
            let round = (key as f32 / KEYS as f32 + begins + air * 0.5 - 0.25).fract();
            let (front, up) = if round < air {
                let share = round / air;
                (far * -(share * std::f32::consts::PI).cos(), high * (share * std::f32::consts::PI).sin())
            } else {
                (far * (1.0 - (round - air) / (1.0 - air) * 2.0), 0.0)
            };
            let (front, up) = if ahead == 0.0 { (0.0, 0.0) } else { (front, up) };
            let down = 0.87 - 0.05 - 0.08 - up;
            let (turned, bent) = (front.atan2(down), (front.hypot(down) / (2.0 * BONE)).min(1.0).acos());
            let (thigh, shin) = (turned + bent - KNEE, turned - bent + KNEE);
            for (turns, angle) in turns.iter_mut().zip([thigh, shin - thigh, -shin]) {
                turns.push(Quat::from_rotation_x(angle));
            }
        }
        for (name, values) in ["UpLeg", "Leg", "Foot"].into_iter().zip(turns) {
            let keys = Keys { between: Between::Linear, times: times.clone(), values };
            tracks.push((joint(&format!(":{side}{name}")), Track::Rotation(keys)));
        }
    }
    Clip { name: name.into(), seconds, tracks }
}

fn rig() -> Arc<Rig> {
    let mut rig = (*somebody_for_tests()).clone();
    // Whoever runs lifts their feet as high as the standard player does.
    let clips = [("Idle", 0.0, (1.0, 0.5, 0.0)), ("Walk", 1.4, (1.0, 0.5, 0.12)), ("Run", 3.6, (0.6, 0.6, 0.38))];
    let clips = clips.map(|(name, ahead, long)| steps(&rig, name, ahead, long));
    rig.clips.extend(clips);
    assert!(rig.is_sound());
    Arc::new(rig)
}

/// Somebody who walks by themselves on level ground, with the figure below. It looks along -Z.
fn world() -> (World, EntityId, EntityId) {
    let mut world = World::new();
    let ground = world.spawn("ground");
    world.set_spatial(ground, Spatial::D3(Transform3D::at(Vec3::NEG_Y * 0.5)));
    world.add(ground, Collider3D { size: Vec3::new(60.0, 1.0, 60.0), ..Default::default() });
    let hero = world.spawn("Hero");
    world.set_spatial(hero, Spatial::D3(Transform3D::at(Vec3::Y * 0.001)));
    world.add(hero, CharacterBody3D::default());
    let (shape, offset) = (ColliderShape3D::Capsule, Vec3::Y * 0.9);
    world.add(hero, Collider3D { shape, radius: 0.3, height: 1.8, offset, ..Default::default() });
    world.add(hero, Locomotion3D::default());
    let figure = world.spawn_child(hero, "Figure").unwrap();
    world.set_spatial(figure, Spatial::D3(Transform3D::default()));
    let asset = AssetPath::new("hero.glb");
    world.add(figure, Mesh3D { asset: asset.clone(), ..Default::default() });
    world.add(figure, Animator3D::default());
    world.add(figure, Ragdoll3D::default());
    provide_rig(&mut world, &asset, Some(&rig()));
    go_on(&mut world, 30);
    (world, hero, figure)
}

fn go_on(world: &mut World, ticks: usize) {
    (0..ticks).for_each(|_| world.fixed_update(TICK));
}

fn own(world: &mut World, hero: EntityId) -> &mut Locomotion3D {
    world.get_mut::<Locomotion3D>(hero).unwrap()
}

fn at(world: &World, id: EntityId) -> Vec3 {
    world.world_matrix(id).unwrap().translation.into()
}

fn front(world: &World, figure: EntityId) -> Vec2 {
    flat(world.world_matrix(figure).unwrap().transform_vector3(Vec3::NEG_Z)).normalize()
}

/// Both ankles in the world.
fn ankles(world: &World, figure: EntityId) -> [Vec3; 2] {
    let (rig, mut made) = (rig(), Poses::default());
    world.get::<Animator3D>(figure).unwrap().pose(&rig, 1.0, &mut made);
    let matrix = Affine3A::from(world.world_matrix(figure).unwrap());
    let places = rig.joints_of(&made.pose);
    ["LeftFoot", "RightFoot"].map(|name| {
        let joint = rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        (matrix * places[joint]).translation.into()
    })
}

/// Goes on until an order ends, for so many ticks at most. Gives how it ended and after how many.
fn wait(world: &mut World, hero: EntityId, number: u32, most: usize, mut each: impl FnMut(&mut World)) -> (Option<bool>, usize) {
    for tick in 0..most {
        world.fixed_update(TICK);
        each(world);
        let ends = world.resources.get::<LocomotionEnds3D>().map_or(&[][..], |ends| &ends.0);
        if let Some((.., well)) = ends.iter().find(|end| (end.0, end.1) == (hero, number)) {
            return (Some(*well), tick);
        }
    }
    (None, most)
}

#[test]
fn clips_say_how_fast_they_go() {
    let rig = rig();
    let known = Known::of(&rig, &Arc::new(Anatomy::of(&rig)), &Locomotion3D::default());
    assert!((known.leg - 0.82).abs() < 0.01, "{}", known.leg);
    let [stands, crouches] = &known.gaits;
    assert_eq!((stands.idle.as_str(), stands.ways[0].len()), ("Idle", 2), "{stands:?}");
    for (gait, speed) in stands.ways[0].iter().zip([1.4, 3.6]) {
        assert!((gait.velocity - Vec2::new(0.0, speed)).length() < speed * 0.06, "{gait:?}");
        // The left foot is highest after a quarter.
        assert!((gait.from - 0.25).abs() < 0.05, "{gait:?}");
    }
    assert_eq!(crouches, stands, "without clips for it they walk upright");
}

#[test]
fn somebody_walks_to_a_place_and_says_so() {
    let (mut world, hero, figure) = world();
    assert_eq!(world.get::<Animator3D>(figure).unwrap().clip, "Idle");
    let goal = Vec3::new(4.0, 0.0, 3.0);
    let number = own(&mut world, hero).walk_to(goal, None, None);
    let mut fastest = 0.0f32;
    let (ended, ticks) = wait(&mut world, hero, number, 600, |world| fastest = fastest.max(own(world, hero).now.velocity.length()));
    assert_eq!(ended, Some(true));
    // Five metres at 1.5 a second, and a little for getting going and coming to a halt.
    assert!((200..300).contains(&ticks), "{ticks} ticks");
    assert!((fastest - 1.5).abs() < 0.05, "{fastest}");
    assert!(front(&world, figure).dot(flat(goal).normalize()) > 0.99, "it looks where it goes");
    go_on(&mut world, 30);
    assert!(flat(at(&world, hero)).distance(flat(goal)) < 0.15, "{}", at(&world, hero));
    assert_eq!(world.get::<Animator3D>(figure).unwrap().clip, "Idle");
    assert!(!own(&mut world, hero).is_busy());
}

#[test]
fn the_clip_goes_with_the_speed_a_script_gives_the_body() {
    let (mut world, hero, figure) = world();
    for (speed, clip) in [(1.4, "Walk"), (3.6, "Run"), (0.0, "Idle")] {
        for _ in 0..60 {
            world.get_mut::<CharacterBody3D>(hero).unwrap().velocity = Vec3::X * speed;
            world.fixed_update(TICK);
        }
        assert_eq!(world.get::<Animator3D>(figure).unwrap().clip, clip, "at {speed}");
        assert!((own(&mut world, hero).now.velocity.length() - speed).abs() < 0.02);
    }
    assert!(front(&world, figure).dot(Vec2::X) > 0.999);
}

#[test]
fn feet_that_stand_stay_where_they_are_while_somebody_walks() {
    let (mut world, hero, figure) = world();
    own(&mut world, hero).walk_to(Vec3::NEG_Z * 20.0, None, None);
    go_on(&mut world, 60);
    let mut last = ankles(&world, figure);
    let (mut slid, mut gone) = (0.0, 0.0);
    for _ in 0..120 {
        let before = at(&world, hero);
        world.fixed_update(TICK);
        let now = ankles(&world, figure);
        let stands = usize::from(now[1].y < now[0].y);
        slid += flat(now[stands]).distance(flat(last[stands]));
        gone += flat(at(&world, hero)).distance(flat(before));
        last = now;
    }
    assert!(slid < gone * 0.12, "they slide {slid} m on {gone} m");
}

#[test]
fn a_wall_in_the_way_ends_the_order() {
    let (mut world, hero, _) = world();
    let wall = world.spawn("wall");
    world.set_spatial(wall, Spatial::D3(Transform3D::at(Vec3::new(0.0, 1.0, -2.0))));
    world.add(wall, Collider3D { size: Vec3::new(8.0, 2.0, 0.2), ..Default::default() });
    let number = own(&mut world, hero).run_to(Vec3::NEG_Z * 6.0, None, None);
    let (ended, ticks) = wait(&mut world, hero, number, 600, |_| {});
    assert_eq!(ended, Some(false));
    assert!(ticks < 180, "{ticks} ticks");
    // Another order takes the place of the one before, which ends at once.
    let first = own(&mut world, hero).walk_to(Vec3::Z * 5.0, None, None);
    let second = own(&mut world, hero).walk_to(Vec3::X * 2.0, None, None);
    assert_eq!(wait(&mut world, hero, first, 3, |_| {}).0, Some(false));
    assert_eq!(wait(&mut world, hero, second, 600, |_| {}).0, Some(true));
}

#[test]
fn somebody_walks_to_the_side_and_looks_at_you() {
    let (mut world, hero, figure) = world();
    let you = Vec3::NEG_Z * 8.0;
    let number = own(&mut world, hero).walk_to(Vec3::X * 3.0, Some(you.into()), None);
    let mut turned = 0.0f32;
    let (ended, _) = wait(&mut world, hero, number, 600, |world| {
        let way = flat(you - at(world, hero)).normalize();
        assert!(front(world, figure).dot(way) > 0.98, "it looks {}", front(world, figure));
        let bearing = world.get::<Animator3D>(figure).unwrap().bearing().clone();
        turned = bearing.map_or(turned, |bearing| turned.min(bearing.now.legs));
    });
    assert_eq!(ended, Some(true));
    // No clip goes to the side here, so the legs do, to the right.
    assert!(turned < -1.3, "the legs were turned by {turned}");
    go_on(&mut world, 60);
    assert_eq!(own(&mut world, hero).now.legs, 0.0);
}

#[test]
fn feet_step_while_somebody_turns_on_the_spot() {
    let (mut world, hero, figure) = world();
    let began = ankles(&world, figure);
    let number = own(&mut world, hero).turn_to(Vec3::Z * 5.0, None);
    let (mut last, mut stood, mut count) = (began, [false; 2], 0);
    let mut check = |world: &mut World| {
        let now = ankles(world, figure);
        let feet = own(world, hero).now.feet.clone();
        let stands = [0, 1].map(|foot| feet.as_ref().is_some_and(|feet| feet[foot].swing.is_none()));
        let held = own(world, hero).now.held;
        for foot in 0..2 {
            let went = flat(now[foot]).distance(flat(last[foot]));
            if stands[foot] && stood[foot] && held >= 1.0 {
                assert!(went < 0.004, "a foot that stands went {went} m");
            }
            count += usize::from(stood[foot] && !stands[foot] && feet.is_some());
        }
        assert!(stands[0] || stands[1] || feet.is_none(), "both feet are in the air");
        (last, stood) = (now, stands);
    };
    let (ended, ticks) = wait(&mut world, hero, number, 300, &mut check);
    assert_eq!(ended, Some(true));
    assert!((45..100).contains(&ticks), "half a turn took {ticks} ticks");
    (0..60).for_each(|_| {
        world.fixed_update(TICK);
        check(&mut world);
    });
    assert!((3..12).contains(&count), "{count} steps");
    assert!(front(&world, figure).dot(Vec2::Y) > 0.999);
    assert!(own(&mut world, hero).now.feet.is_none(), "the clip has the feet again");
    // The feet have changed sides, and stand as they did before.
    let ends = ankles(&world, figure);
    for foot in 0..2 {
        assert!(flat(ends[foot]).distance(-flat(began[foot])) < 0.03, "{ends:?} {began:?}");
    }
}

#[test]
fn a_turn_takes_the_time_it_is_given() {
    let (mut world, hero, figure) = world();
    let number = own(&mut world, hero).turn_to(Vec3::X * 5.0, Some(1.5));
    let (ended, ticks) = wait(&mut world, hero, number, 300, |_| {});
    assert_eq!(ended, Some(true));
    assert!((80..=92).contains(&ticks), "{ticks} ticks");
    assert!(front(&world, figure).dot(Vec2::X) > 0.999);
}

/// What became of somebody who was pushed: how many steps they took, whether they fell, and how far they went.
fn pushed(impulse: Vec3, skill: f32) -> (usize, bool, f32) {
    let (mut world, hero, figure) = world();
    own(&mut world, hero).balance = skill;
    own(&mut world, hero).apply_impulse(impulse, None);
    let (mut swung, mut steps) = ([false; 2], 0);
    for _ in 0..240 {
        world.fixed_update(TICK);
        if world.get::<Ragdoll3D>(figure).unwrap().active {
            return (steps, true, at(&world, hero).length());
        }
        let own = own(&mut world, hero);
        let swings = own.now.feet.as_ref().map_or([false; 2], |feet| [0, 1].map(|foot| feet[foot].swing.is_some()));
        if own.now.lost.is_lost {
            steps += (0..2).filter(|foot| swings[*foot] && !swung[*foot]).count();
        }
        swung = swings;
    }
    let now = own(&mut world, hero).now.clone();
    assert!(!now.lost.is_lost && now.velocity.length() < 0.02 && now.lean[0].length() < 0.02, "still at it: {now:?}");
    assert!(now.feet.is_none(), "the feet are the clip's again: {now:?}");
    (steps, false, at(&world, hero).length())
}

#[test]
fn a_push_is_swayed_off_or_caught_with_steps_or_ends_on_the_ground() {
    let ways = [Vec3::NEG_Z, Vec3::Z, Vec3::X, Vec3::NEG_X];
    for way in ways {
        // Newton seconds on 70 kg.
        let (steps, fell, _) = pushed(way * 12.0, 0.5);
        assert!(!fell && steps == 0, "a nudge to {way}: {steps} steps, fell {fell}");
        let (_, fell, _) = pushed(way * 320.0, 0.5);
        assert!(fell, "a blow to {way}");
        let (_, fell, _) = pushed(way * 110.0, 0.0);
        assert!(fell, "without any skill, to {way}");
    }
    for (way, strength) in ways.into_iter().zip([110.0, 95.0, 55.0, 55.0]) {
        let (steps, fell, far) = pushed(way * strength, 0.5);
        assert!(!fell && (1..=4).contains(&steps), "to {way}: {steps} steps, fell {fell}");
        assert!((0.1..1.6).contains(&far), "to {way} it went {far} m");
    }
}

#[test]
fn hips_stay_up_while_somebody_catches_themselves_and_a_very_hard_push_is_a_fall_at_once() {
    let rig = rig();
    let hips = rig.joints.iter().position(|joint| joint.name.ends_with("Hips")).unwrap();
    for way in (0..8).map(|at| Vec2::from_angle(at as f32 * std::f32::consts::FRAC_PI_4)) {
        for strength in [0.4, 0.7, 1.0] {
            let (mut world, hero, figure) = world();
            let number = own(&mut world, hero).stumble(super::along(way) * 10.0, strength);
            let mut lowest = f32::MAX;
            let (ended, _) = wait(&mut world, hero, number, 400, |world| {
                let mut made = Poses::default();
                world.get::<Animator3D>(figure).unwrap().pose(&rig, 1.0, &mut made);
                let place = Affine3A::from(world.world_matrix(figure).unwrap()) * rig.joints_of(&made.pose)[hips];
                lowest = lowest.min(place.translation.y);
            });
            assert!(ended == Some(true) && lowest > 0.45, "toward {way} with {strength} it ended {ended:?}, hips at {lowest}");
        }
        let (mut world, hero, figure) = world();
        let heavy = drives::mass_of(&world, Some(figure)) * 4.0;
        own(&mut world, hero).apply_impulse(super::along(way) * heavy, None);
        go_on(&mut world, 24);
        assert!(world.get::<Ragdoll3D>(figure).unwrap().active, "4 m/s toward {way}");
    }
}

#[test]
fn an_ordered_stumble_never_ends_on_the_ground() {
    for (toward, strength) in [(Vec3::NEG_Z, 1.0), (Vec3::Z, 1.0), (Vec3::X, 1.0), (Vec3::new(1.0, 0.0, 1.0), 0.5), (Vec3::NEG_X, 0.0)] {
        let (mut world, hero, figure) = world();
        own(&mut world, hero).balance = 0.1;
        let number = own(&mut world, hero).stumble(toward, strength);
        let (ended, ticks) = wait(&mut world, hero, number, 400, |_| {});
        assert_eq!(ended, Some(true), "toward {toward} with {strength} after {ticks} ticks");
        assert!(!world.get::<Ragdoll3D>(figure).unwrap().active);
    }
}

#[test]
fn somebody_falls_and_gets_up_when_told() {
    let (mut world, hero, figure) = world();
    let number = own(&mut world, hero).fall();
    let (ended, _) = wait(&mut world, hero, number, 600, |_| {});
    assert_eq!(ended, Some(true));
    assert_eq!(world.get::<Ragdoll3D>(figure).unwrap().state(), RagdollState3D::Lying);
    // Nobody walks while they lie.
    let walks = own(&mut world, hero).walk_to(Vec3::X * 3.0, None, None);
    assert_eq!(wait(&mut world, hero, walks, 5, |_| {}).0, Some(false));
    let up = own(&mut world, hero).get_up();
    assert_eq!(wait(&mut world, hero, up, 600, |_| {}).0, Some(true));
    let walks = own(&mut world, hero).walk_to(Vec3::X * 3.0, None, None);
    assert_eq!(wait(&mut world, hero, walks, 600, |_| {}).0, Some(true));
}

#[test]
fn a_clip_that_is_ordered_plays_to_its_end() {
    let (mut world, hero, figure) = world();
    let number = own(&mut world, hero).play("from the back", None);
    let mut played = 0;
    let (ended, ticks) = wait(&mut world, hero, number, 300, |world| {
        played += usize::from(world.get::<Animator3D>(figure).unwrap().clip == "from the back");
    });
    assert_eq!(ended, Some(true));
    assert!((118..126).contains(&ticks) && played + 3 > ticks, "{ticks} ticks, {played} of them with the clip");
    assert_eq!(world.get::<Animator3D>(figure).unwrap().clip, "Idle");
    let number = own(&mut world, hero).play("no such clip", None);
    assert_eq!(wait(&mut world, hero, number, 3, |_| {}).0, Some(false));
    // The same for one that a script plays itself, and it goes on as long as it loops.
    world.get_mut::<Animator3D>(figure).unwrap().play("from the back", 0.1);
    go_on(&mut world, 200);
    assert_eq!(world.get::<Animator3D>(figure).unwrap().clip, "from the back");
}

#[test]
fn somebody_without_legs_or_model_does_what_it_can() {
    let (mut world, hero, figure) = world();
    world.destroy(figure);
    let number = own(&mut world, hero).walk_to(Vec3::X * 2.0, None, None);
    assert_eq!(wait(&mut world, hero, number, 300, |_| {}).0, Some(true));
    own(&mut world, hero).apply_impulse(Vec3::X * 500.0, None);
    let number = own(&mut world, hero).fall();
    assert_eq!(wait(&mut world, hero, number, 3, |_| {}).0, Some(false), "nothing of it can fall");
}

fn block(world: &mut World, at: Vec3, size: Vec3) -> EntityId {
    let block = world.spawn("block");
    world.set_spatial(block, Spatial::D3(Transform3D::at(at)));
    world.add(block, Collider3D { size, ..Default::default() });
    block
}

/// Whoever looks there doesn't see where they go, which is along -Z.
const ASIDE: Vec3 = Vec3::new(60.0, 1.6, -10.0);

/// Goes ahead at a speed for so many ticks. Gives whether it stumbled, and whether it fell.
fn goes(world: &mut World, (hero, figure): (EntityId, EntityId), speed: f32, ticks: usize) -> (bool, bool) {
    own(world, hero).run_speed = speed;
    own(world, hero).run_to(Vec3::NEG_Z * 40.0, None, None);
    let mut stumbled = false;
    for _ in 0..ticks {
        world.fixed_update(TICK);
        stumbled |= own(world, hero).is_stumbling();
        if world.get::<Ragdoll3D>(figure).unwrap().active {
            return (stumbled, true);
        }
    }
    (stumbled, false)
}

#[test]
fn somebody_who_walks_trips_over_what_lies_around_and_catches_themselves() {
    for (trips, kilograms, stumbles) in [(true, 12.0, true), (true, 0.5, false), (false, 12.0, false)] {
        let (mut world, hero, figure) = world();
        own(&mut world, hero).can_trip = trips;
        let crate_ = block(&mut world, Vec3::new(0.0, 0.13, -2.5), Vec3::new(1.2, 0.26, 0.3));
        world.add(crate_, RigidBody3D { mass: Some(kilograms), ..Default::default() });
        let (stumbled, fell) = goes(&mut world, (hero, figure), 1.4, 240);
        assert_eq!((stumbled, fell), (stumbles, false), "over {kilograms} kg, with `trips` {trips}");
    }
}

#[test]
fn whoever_catches_themselves_goes_on_to_where_they_were_going() {
    let ways = [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];
    for (way, strength, on_the_way) in ways.iter().flat_map(|way| [(*way, 0.4, false), (*way, 0.7, false), (*way, 0.4, true)]) {
        let (mut world, hero, figure) = world();
        let goes = |world: &mut World| own(world, hero).walk_to(Vec3::NEG_Z * 6.0, None, None);
        let sent = on_the_way.then(|| goes(&mut world));
        go_on(&mut world, if on_the_way { 70 } else { 0 });
        let toward = at(&world, hero) + way * 10.0;
        own(&mut world, hero).push(Push::Stumble { toward: toward.into(), strength });
        go_on(&mut world, 20);
        assert!(own(&mut world, hero).is_stumbling(), "toward {way}");
        // Or they are sent off while they take their steps.
        let number = sent.unwrap_or_else(|| goes(&mut world));
        let (ended, ticks) = wait(&mut world, hero, number, 900, |_| {});
        let place = at(&world, hero);
        assert_eq!(ended, Some(true), "toward {way} with {strength}, on the way {on_the_way}, {ticks} ticks, at {place}");
        assert!(!world.get::<Ragdoll3D>(figure).unwrap().active);
    }
}

/// How many of 32 trip over something so high, and how many of them fall. A foot is over the edge or not, so it goes by where they
/// come from, and that is 32 places along one step of a run.
fn over(speed: f32, high: f32, skill: f32, looks: bool, kilograms: Option<f32>) -> (usize, usize) {
    let ways = (0..32).map(|begins| {
        let (mut world, hero, figure) = world();
        (own(&mut world, hero).can_trip, own(&mut world, hero).balance) = (true, skill);
        own(&mut world, hero).look_at((!looks).then_some(ASIDE.into()));
        let (front, long) = (-5.0 - begins as f32 * speed * 0.3 / 32.0, if kilograms.is_some() { 0.3 } else { 10.0 });
        let edge = block(&mut world, Vec3::new(0.0, high * 0.5, front - long * 0.5), Vec3::new(1.2, high, long));
        if kilograms.is_some() {
            world.add(edge, RigidBody3D { mass: kilograms, ..Default::default() });
        }
        // Seven metres, and a second to get going.
        goes(&mut world, (hero, figure), speed, (420.0 / speed) as usize + 60)
    });
    ways.fold((0, 0), |all, (stumbled, fell)| (all.0 + usize::from(stumbled || fell), all.1 + usize::from(fell)))
}

#[test]
fn a_kerb_catches_some_who_run_without_looking_and_nobody_who_walks() {
    let walk = over(1.4, 0.14, 0.5, false, None);
    let looks = over(3.6, 0.14, 0.5, true, None);
    let runs = over(3.6, 0.14, 0.5, false, None);
    let clumsy = over(3.6, 0.14, 0.0, false, None);
    // What lies around catches a foot that is still higher, whether they look or not.
    let crates = over(3.6, 0.26, 0.5, true, Some(12.0));
    println!("tripped and fell: {walk:?} {looks:?} {runs:?} {clumsy:?} {crates:?}");
    assert_eq!((walk, looks), ((0, 0), (0, 0)), "a walk, and a run with open eyes");
    let (tripped, fell) = runs;
    assert!((1..16).contains(&tripped) && fell == 0, "of 32 who run {tripped} tripped and {fell} fell");
    let (tripped, fell) = clumsy;
    assert!(tripped > 0 && fell == tripped, "without any skill {tripped} tripped and {fell} fell");
    let (tripped, fell) = crates;
    assert!((4..24).contains(&tripped) && fell == 0, "of 32 who run against a crate {tripped} tripped and {fell} fell");
}

#[test]
#[ignore = "none of 32 who sprint trips yet, see \"Sprinters and kerbs\" in the list for release 16"]
fn a_kerb_catches_some_who_sprint() {
    let (tripped, fell) = over(6.5, 0.14, 0.5, true, None);
    assert!(tripped > 0 && fell > 0, "of 32 who sprint {tripped} tripped and {fell} fell");
}

#[test]
fn stairs_trip_nobody() {
    for begins in 0..8 {
        let (mut world, hero, figure) = world();
        own(&mut world, hero).can_trip = true;
        own(&mut world, hero).look_at(Some(ASIDE.into()));
        for step in 0..8 {
            let (high, front) = (0.16 * (step + 1) as f32, -3.0 - begins as f32 * 0.13 - 0.3 * step as f32);
            block(&mut world, Vec3::new(0.0, high * 0.5, front - 5.0), Vec3::new(4.0, high, 10.0));
        }
        let (stumbled, fell) = goes(&mut world, (hero, figure), 3.6, 150);
        assert!(!stumbled && !fell, "from {begins}");
        assert!(at(&world, hero).y > 1.0, "it has come to {}", at(&world, hero));
    }
}

#[test]
fn an_ordered_trip_goes_on_as_fast_as_somebody_was() {
    for (speed, runs) in [(0.0, false), (1.4, false), (3.6, true)] {
        let (mut world, hero, figure) = world();
        if speed > 0.0 {
            goes(&mut world, (hero, figure), speed, 60);
        }
        let began = at(&world, hero);
        let number = own(&mut world, hero).trip(None);
        let mut bent = false;
        let (ended, ticks) = wait(&mut world, hero, number, 400, |world| bent |= own(world, hero).now.bent != Vec2::ZERO);
        assert_eq!((ended, bent), (Some(true), runs), "at {speed} m/s after {ticks} ticks");
        assert!((15..300).contains(&ticks), "at {speed} m/s it took {ticks} ticks");
        let went = flat(at(&world, hero) - began);
        assert!(went.y < -0.05 && went.x.abs() < 0.3, "at {speed} m/s it went {went}");
        assert!(!world.get::<Ragdoll3D>(figure).unwrap().active);
    }
}

#[test]
fn a_limb_gives_way_where_it_is_hit_and_the_figure_walks_on() {
    let (mut world, hero, figure) = world();
    let rig = rig();
    // Where a joint is, seen from the figure, with all that is done to the clips and without it.
    let joint = |world: &World, name: &str| {
        let joint = rig.joints.iter().position(|joint| joint.name.ends_with(name)).unwrap();
        let mut animator = world.get::<Animator3D>(figure).unwrap().clone();
        let mut made = Poses::default();
        animator.pose(&rig, 1.0, &mut made);
        let with = rig.joints_of(&made.pose)[joint].translation;
        *animator.bearing_mut() = None;
        animator.pose(&rig, 1.0, &mut made);
        Vec3::from(with - rig.joints_of(&made.pose)[joint].translation)
    };
    let number = own(&mut world, hero).walk_to(Vec3::NEG_Z * 4.0, None, None);
    go_on(&mut world, 40);
    assert!(joint(&world, ":LeftHand").length() < 1.0e-3);
    // A blow from ahead on the left shoulder.
    let shoulder = at(&world, hero) + Vec3::new(-0.2, 1.42, -0.1);
    own(&mut world, hero).apply_impulse(Vec3::Z * 25.0, Some(shoulder));
    let (mut most, mut other) = (Vec3::ZERO, 0.0f32);
    for _ in 0..12 {
        go_on(&mut world, 1);
        let now = joint(&world, ":LeftHand");
        if now.length() > most.length() {
            most = now;
        }
        other = other.max(joint(&world, ":RightFoot").length());
    }
    assert!(most.z.abs() > 0.02 && most.length() < 0.6, "the hand gave way by {most}");
    assert!(other < 0.02, "the other foot by {other}");
    let (ended, _) = wait(&mut world, hero, number, 400, |_| {});
    assert_eq!(ended, Some(true));
    assert!(joint(&world, ":LeftHand").length() < 1.0e-3, "it is back");
}

#[test]
fn somebody_goes_to_an_entity_wherever_that_moves() {
    let (mut world, hero, figure) = world();
    let lamp = world.spawn("Lamp");
    world.set_spatial(lamp, Spatial::D3(Transform3D::at(Vec3::new(2.0, 0.0, -2.0))));
    // It goes away more slowly than somebody walks, and then stays.
    let moves = |world: &mut World| {
        let at = &mut world.entity_mut(lamp).unwrap().transform3d_mut().unwrap().position;
        at.x = (at.x + 1.2 * TICK).min(5.0);
    };
    let number = own(&mut world, hero).walk_to(lamp, None, None);
    let (ended, ticks) = wait(&mut world, hero, number, 900, moves);
    assert_eq!(ended, Some(true), "after {ticks} ticks at {}", at(&world, hero));
    let far = flat(at(&world, lamp) - at(&world, hero)).length();
    assert!(far < 0.2, "it stands {far} m beside it");
    // The body stays turned to it, and forgets it once it is gone.
    world.entity_mut(lamp).unwrap().transform3d_mut().unwrap().position = Vec3::new(5.0, 0.0, 6.0);
    own(&mut world, hero).face(Some(lamp.into()));
    go_on(&mut world, 120);
    let way = flat(at(&world, lamp) - at(&world, hero)).normalize();
    assert!(front(&world, figure).dot(way) > 0.99, "it looks {} instead of {way}", front(&world, figure));
    let number = own(&mut world, hero).run_to(lamp, None, None);
    go_on(&mut world, 20);
    world.destroy(lamp);
    let (ended, ticks) = wait(&mut world, hero, number, 10, |_| {});
    assert_eq!((ended, ticks), (Some(false), 0));
    assert_eq!(own(&mut world, hero).facing, None);
    go_on(&mut world, 60);
    assert_eq!(own(&mut world, hero).state(), LocomotionState3D::Standing);
}

#[test]
fn nobody_walks_into_somebody_else() {
    let (mut world, hero, _) = world();
    let other = world.spawn("Other");
    world.set_spatial(other, Spatial::D3(Transform3D::at(Vec3::new(0.0, 0.001, -5.0))));
    world.add(other, CharacterBody3D::default());
    world.add(other, Collider3D { shape: ColliderShape3D::Capsule, radius: 0.3, height: 1.8, offset: Vec3::Y * 0.9, ..Default::default() });
    let number = own(&mut world, hero).walk_to(other, None, None);
    assert_eq!(wait(&mut world, hero, number, 600, |_| {}).0, Some(true));
    go_on(&mut world, 60);
    let far = flat(at(&world, other) - at(&world, hero)).length();
    assert!((0.75..1.05).contains(&far), "it stands {far} m before them");
}

#[test]
fn it_says_what_it_does_each_time_that_changes() {
    use LocomotionState3D::{Down, Moving, Standing, Stumbling};
    let (mut world, hero, _) = world();
    let mut told = vec![];
    let mut hears = |world: &mut World| {
        let changes = world.resources.get::<LocomotionChanges3D>().map_or(&[][..], |changes| &changes.0);
        told.extend(changes.iter().filter(|(who, _)| *who == hero).map(|(_, state)| *state));
    };
    let number = own(&mut world, hero).walk_to(Vec3::X * 2.0, None, None);
    wait(&mut world, hero, number, 600, &mut hears);
    let stands = |world: &mut World, hears: &mut dyn FnMut(&mut World)| {
        for _ in 0..90 {
            world.fixed_update(TICK);
            hears(world);
        }
    };
    stands(&mut world, &mut hears);
    let number = own(&mut world, hero).stumble(Vec3::X * 9.0, 1.0);
    wait(&mut world, hero, number, 400, &mut hears);
    stands(&mut world, &mut hears);
    let number = own(&mut world, hero).fall();
    wait(&mut world, hero, number, 600, &mut hears);
    let number = own(&mut world, hero).get_up();
    wait(&mut world, hero, number, 600, &mut hears);
    stands(&mut world, &mut hears);
    // It may walk the last bit of a stumble off.
    told.dedup();
    let after = told.iter().position(|state| *state == Stumbling).unwrap();
    assert_eq!(told[..=after], [Moving, Standing, Stumbling]);
    let down = told.iter().position(|state| *state == Down).unwrap();
    assert!(told[after + 1..down].iter().all(|state| matches!(state, Moving | Standing)), "{told:?}");
    assert_eq!((told[down - 1], *told.last().unwrap()), (Standing, Standing), "{told:?}");
}

/// Pushes somebody who stands at a place. Gives whether they fell, where they are at the end, and how far an ankle came to -Z.
fn pushed_at(build: impl Fn(&mut World), place: Vec3, impulse: Vec3) -> (bool, Vec3, f32) {
    let (mut world, hero, figure) = world();
    build(&mut world);
    world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = place;
    go_on(&mut world, 30);
    assert!(at(&world, hero).distance(place) < 0.05, "it doesn't stand at {place} but at {}", at(&world, hero));
    own(&mut world, hero).apply_impulse(impulse, None);
    let mut far = f32::MAX;
    for _ in 0..240 {
        world.fixed_update(TICK);
        if world.get::<Ragdoll3D>(figure).unwrap().active {
            return (true, at(&world, hero), far);
        }
        far = ankles(&world, figure).iter().map(|ankle| ankle.z).fold(far, f32::min);
    }
    (false, at(&world, hero), far)
}

#[test]
fn a_catching_step_needs_ground_and_stops_before_a_wall() {
    // Two metres up, and the edge is at 1.5.
    let stage = |world: &mut World| {
        block(world, Vec3::Y, Vec3::new(3.0, 2.0, 3.0));
    };
    let (fell, place, _) = pushed_at(stage, Vec3::new(-1.0, 2.001, 0.0), Vec3::X * 55.0);
    assert!(!fell && place.y > 1.9, "in the middle, at {place}");
    let (fell, place, _) = pushed_at(stage, Vec3::new(1.4, 2.001, 0.0), Vec3::X * 90.0);
    assert!(fell, "at the edge, at {place}");
    // The wall begins at -0.7 and is thin enough for a foot to come down behind it.
    let wall = |world: &mut World| {
        block(world, Vec3::new(0.0, 1.0, -0.75), Vec3::new(4.0, 2.0, 0.1));
    };
    let (fell, place, far) = pushed_at(wall, Vec3::Y * 0.001, Vec3::NEG_Z * 90.0);
    assert!(!fell && place.z > -0.45, "before the wall, at {place}");
    assert!(far > -0.68, "an ankle came to {far}, into the wall");
}

#[test]
fn somebody_goes_down_stairs_without_falling_or_flying() {
    for speed in [1.4, 3.6] {
        let (mut world, hero, _) = world();
        for step in 0..8 {
            let high = 0.16 * (8 - step) as f32;
            block(&mut world, Vec3::new(0.0, high * 0.5, -1.0 - 0.3 * step as f32), Vec3::new(4.0, high, 0.3));
        }
        block(&mut world, Vec3::new(0.0, 0.64, 1.15), Vec3::new(4.0, 1.28, 4.0));
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::new(0.0, 1.281, 2.5);
        go_on(&mut world, 30);
        own(&mut world, hero).can_trip = true;
        own(&mut world, hero).run_speed = speed;
        own(&mut world, hero).run_to(Vec3::NEG_Z * 40.0, None, None);
        let mut flew = 0;
        // From 2.5 m before the edge to well behind the last step, which ends at 3.25 m, and some more to get going.
        for _ in 0..(7.5 / speed / TICK) as usize {
            world.fixed_update(TICK);
            flew += usize::from(own(&mut world, hero).now.aloft > 0.07);
            let state = own(&mut world, hero).state();
            let keeps_on = matches!(state, LocomotionState3D::Standing | LocomotionState3D::Moving);
            assert!(keeps_on, "{state:?} at {}", at(&world, hero));
        }
        let place = at(&world, hero);
        assert!(place.y < 0.05 && place.z < -3.0, "at {speed} m/s it has come to {place}");
        assert!(flew == 0, "at {speed} m/s it was in the air for {flew} ticks");
    }
}

#[test]
fn somebody_walks_and_is_pushed_on_a_slope_as_on_level_ground() {
    for degrees in [-20.0f32, 20.0] {
        let (mut world, hero, figure) = world();
        let slope = block(&mut world, Vec3::ZERO, Vec3::new(20.0, 1.0, 20.0));
        let turned = Quat::from_rotation_x(degrees.to_radians());
        // Its top goes through where they stand, well above the level ground.
        let transform = world.entity_mut(slope).unwrap().transform3d_mut().unwrap();
        (transform.rotation, transform.position) = (turned, Vec3::Y * 5.0 - turned * Vec3::Y * 0.5);
        world.entity_mut(hero).unwrap().transform3d_mut().unwrap().position = Vec3::Y * 5.02;
        go_on(&mut world, 60);
        let began = at(&world, hero);
        assert!((4.9..5.1).contains(&began.y) && flat(began).length() < 0.1, "it stands at {began}");
        own(&mut world, hero).can_trip = true;
        own(&mut world, hero).apply_impulse(Vec3::NEG_Z * 60.0, None);
        for _ in 0..240 {
            world.fixed_update(TICK);
            assert!(!world.get::<Ragdoll3D>(figure).unwrap().active, "it fell on {degrees} degrees");
        }
        assert_eq!(own(&mut world, hero).state(), LocomotionState3D::Standing);
        let (stumbled, fell) = goes(&mut world, (hero, figure), 1.4, 240);
        assert!(!stumbled && !fell, "on {degrees} degrees");
        let went = at(&world, hero) - began;
        assert!(went.z < -4.0 && went.y.abs() > 1.0, "on {degrees} degrees it went {went}");
    }
}

#[test]
fn a_snapshot_goes_on_the_same_way_from_the_middle_of_everything() {
    let codecs = standard_snapshot_codecs(None).unwrap();
    let (mut world, hero, figure) = world();
    let lamp = world.spawn("Lamp");
    world.set_spatial(lamp, Spatial::D3(Transform3D::at(Vec3::new(3.0, 0.0, -9.0))));
    let loose = block(&mut world, Vec3::new(1.2, 0.13, -3.6), Vec3::new(1.2, 0.26, 0.3));
    world.add(loose, RigidBody3D { mass: Some(12.0), ..Default::default() });
    own(&mut world, hero).can_trip = true;
    let does = |world: &mut World, tick: usize| {
        let own = own(world, hero);
        match tick {
            10 => drop(own.walk_to(lamp, None, None)),
            60 => own.look_at(Some(lamp.into())),
            300 => own.apply_impulse(Vec3::X * 60.0, None),
            420 => drop(own.turn_to(Vec3::Z * 9.0, Some(0.8))),
            480 => drop(own.trip(Some(Vec3::X.into()))),
            600 => own.apply_impulse(Vec3::NEG_X * 40.0, Some(Vec3::new(0.0, 1.4, 0.0))),
            660 => own.apply_impulse(Vec3::Z * 330.0, None),
            900 => drop(own.get_up()),
            _ => {}
        }
        world.fixed_update(TICK);
    };
    const LAST: usize = 1200;
    let mut states = vec![];
    let mut kept = vec![];
    for tick in 0..LAST {
        if tick % 47 == 0 {
            kept.push((tick, world.snapshot(&codecs).unwrap()));
        }
        does(&mut world, tick);
        states.push(own(&mut world, hero).state());
    }
    use LocomotionState3D::{Down, Moving, Standing, Stumbling};
    assert!([Down, Moving, Standing, Stumbling].iter().all(|state| states.contains(state)), "not all of it was seen");
    let end = world.snapshot(&codecs).unwrap();
    let place = at(&world, figure);
    for (begins, snapshot) in kept {
        world.restore(&snapshot, &codecs).unwrap();
        for tick in begins..LAST {
            does(&mut world, tick);
            assert_eq!(own(&mut world, hero).state(), states[tick], "from {begins} on it does something else in tick {tick}");
        }
        assert_eq!(at(&world, figure), place, "from tick {begins} on");
        assert!(world.snapshot(&codecs).unwrap() == end, "from tick {begins} on it ends another way");
    }
}
