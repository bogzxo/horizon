//! Figures that walk in real worlds, with physics and waters.

use super::*;
use crate::assets2d::standard_snapshot_codecs;
use crate::components3d::{Water3D, NavMesh3D};
use crate::physics3d::{Collider3D, ColliderShape3D};
use crate::scene::{Spatial, Transform3D};

const DT: f32 = 1.0 / 60.0;
const RADIUS: f32 = 0.35;
const HEIGHT: f32 = 1.8;

struct Scene(World);

impl Scene {
    /// A floor of 24 by 24 metres with its top at 0, and an area over it.
    fn new() -> Self {
        let mut scene = Self(World::new());
        scene.block("Floor", Vec3::new(0.0, -0.5, 0.0), Vec3::new(24.0, 1.0, 24.0));
        let area = scene.entity("Area", Vec3::Y * 2.0);
        scene.0.add(area, NavMesh3D { size: Vec3::new(24.0, 8.0, 24.0), ..Default::default() });
        scene
    }

    fn entity(&mut self, name: &str, at: Vec3) -> EntityId {
        let id = self.0.spawn(name);
        self.0.set_spatial(id, Spatial::D3(Transform3D::at(at)));
        id
    }

    fn block(&mut self, name: &str, at: Vec3, size: Vec3) -> EntityId {
        let id = self.entity(name, at);
        self.0.add(id, Collider3D { size, ..Default::default() });
        id
    }

    /// Its entity is at its feet.
    fn figure(&mut self, name: &str, feet: Vec3) -> EntityId {
        let id = self.entity(name, feet);
        let offset = Vec3::Y * HEIGHT * 0.5;
        self.0.add(id, Collider3D { shape: ColliderShape3D::Capsule, radius: RADIUS, height: HEIGHT, offset, ..Default::default() });
        self.0.add(id, CharacterBody3D::default());
        self.0.add(id, NavMeshAgent3D::default());
        id
    }

    fn walker(&mut self, id: EntityId) -> &mut NavMeshAgent3D {
        self.0.get_mut::<NavMeshAgent3D>(id).expect("a walker")
    }

    fn at(&self, id: EntityId) -> Vec3 {
        pose::world_pose(&self.0, id).expect("a place").position
    }

    fn run(&mut self, ticks: u32) {
        (0..ticks).for_each(|_| self.0.fixed_update(DT));
    }

    /// Runs until the walk with a number has ended, and gives what came of it, after how many ticks, and the places on the way.
    fn wait(&mut self, id: EntityId, order: u32, most: u32) -> (bool, u32, Vec<Vec3>) {
        let mut places = Vec::new();
        for tick in 0..most {
            if let Some(there) = self.walker(id).answer(order) {
                return (there, tick, places);
            }
            self.run(1);
            places.push(self.at(id));
        }
        let place = self.at(id);
        panic!("it is still {:?} at {place} after {most} ticks", self.walker(id).walk);
    }

    fn changes(&self) -> Vec<(EntityId, NavigationState3D)> {
        self.0.resources.get::<NavigationChanges3D>().map(|changes| changes.0.clone()).unwrap_or_default()
    }

    fn problems(&self) -> Vec<String> {
        let physics = self.0.resources.get::<Physics3D>().expect("physics");
        physics.problems().iter().map(|problem| problem.message.clone()).collect()
    }
}

#[test]
fn a_figure_walks_around_a_wall_and_says_so() {
    let mut scene = Scene::new();
    scene.block("Wall", Vec3::new(0.0, 1.5, 2.0), Vec3::new(1.0, 3.0, 20.0));
    let hero = scene.figure("Hero", Vec3::new(-4.0, 0.0, 4.0));
    let goal = Vec3::new(4.0, 0.0, 4.0);
    let order = scene.walker(hero).move_to(goal, 0.0);
    assert_eq!(scene.walker(hero).goal(), Some(goal));
    scene.run(1);
    assert_eq!(scene.changes(), [(hero, NavigationState3D::Moving)]);
    scene.run(1);
    assert_eq!(scene.changes(), []);
    let (there, ticks, places) = scene.wait(hero, order, 1200);
    assert!(there, "{:?}", scene.problems());
    // About 26 metres at 3.5 metres a second.
    assert!((380..600).contains(&ticks), "{ticks}");
    assert!(places.iter().any(|place| place.z < -8.0), "around the end of the wall");
    assert_eq!(scene.changes(), [(hero, NavigationState3D::Standing)]);
    assert_eq!(scene.walker(hero).goal(), None);
    scene.run(30);
    let at = scene.at(hero);
    assert!(flat(at - goal).length() < 0.25 && at.y.abs() < 0.05, "{at}");
    scene.run(60);
    assert_eq!(scene.at(hero), at, "it stands");
    assert!(scene.walker(hero).stays_as_it_is());
    // It looks to where it walked last.
    let ahead = pose::world_pose(&scene.0, hero).unwrap().rotation * Vec3::NEG_Z;
    assert!(ahead.z > 0.5, "{ahead}");
}

#[test]
fn a_way_opens_when_a_wall_breaks() {
    let mut scene = Scene::new();
    let wall = scene.block("Wall", Vec3::new(0.0, 1.5, 0.0), Vec3::new(1.0, 3.0, 24.0));
    let hero = scene.figure("Hero", Vec3::new(-4.0, 0.0, 0.0));
    let goal = Vec3::new(4.0, 0.0, 0.0);
    let order = scene.walker(hero).move_to(goal, 0.0);
    let (there, ..) = scene.wait(hero, order, 900);
    assert!(!there);
    assert_eq!(scene.walker(hero).state(), NavigationState3D::Stuck);
    assert!(scene.at(hero).x > -2.0, "it went as near as it could");

    // It breaks while the figure is on its way.
    let order = scene.walker(hero).move_to(goal, 0.0);
    scene.0.destroy(wall);
    let (there, ..) = scene.wait(hero, order, 600);
    assert!(there);

    // A new one is in the way before it was seen.
    let order = scene.walker(hero).move_to(-goal, 0.0);
    scene.run(5);
    scene.block("Wall", Vec3::new(0.0, 1.5, 3.0), Vec3::new(1.0, 3.0, 18.0));
    let (there, _, places) = scene.wait(hero, order, 900);
    assert!(there && places.iter().any(|place| place.z < -6.0));
}

#[test]
fn a_figure_goes_along_a_line_and_around_what_stands_on_it() {
    let mut scene = Scene::new();
    scene.block("Crate", Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 3.0));
    let guard = scene.figure("Guard", Vec3::new(-6.0, 0.0, 5.0));
    let line = vec![Vec3::new(-8.0, 0.5, 0.0), Vec3::new(8.0, 0.5, 0.0)];
    let once = scene.walker(guard).follow(line.clone(), false, false);
    let (there, _, places) = scene.wait(guard, once, 1200);
    assert!(there);
    // The five metres to the line count for neither. Around the crate, two metres to the side, it can't be on it.
    let along: Vec<_> = places.iter().skip_while(|place| place.z.abs() >= 0.2).collect();
    let on_it = along.iter().filter(|place| place.z.abs() < 0.2).count();
    assert!(on_it * 2 > along.len(), "{on_it} of {}", along.len());

    let round = scene.walker(guard).follow(line, false, true);
    let (mut lowest, mut highest) = (f32::MAX, f32::MIN);
    for tick in 0..1500 {
        scene.run(1);
        if tick > 100 {
            (lowest, highest) = (lowest.min(scene.at(guard).x), highest.max(scene.at(guard).x));
        }
    }
    assert!(lowest < -7.5 && highest > 7.5, "{lowest} {highest}");
    assert_eq!(scene.walker(guard).answer(round), None);
    scene.walker(guard).stop();
    assert_eq!(scene.walker(guard).answer(round), Some(false));
}

#[test]
fn figures_make_way_for_each_other() {
    let mut scene = Scene::new();
    let walkers: Vec<_> = (0..8)
        .map(|n| {
            let x = if n % 2 == 0 { -7.0 } else { 7.0 };
            (scene.figure("Walker", Vec3::new(x, 0.0, (n / 2) as f32 * 1.2)), -x)
        })
        .collect();
    let orders: Vec<_> = walkers
        .iter()
        .map(|(id, x)| {
            let z = scene.at(*id).z;
            scene.walker(*id).move_to(Vec3::new(*x, 0.0, z), 0.3)
        })
        .collect();
    let mut nearest = f32::MAX;
    for _ in 0..600 {
        scene.run(1);
        for (n, (one, _)) in walkers.iter().enumerate() {
            for (other, _) in &walkers[n + 1..] {
                nearest = nearest.min(scene.at(*one).distance(scene.at(*other)));
            }
        }
    }
    for ((id, _), order) in walkers.iter().zip(orders) {
        assert_eq!(scene.walker(*id).answer(order), Some(true));
    }
    assert!(nearest > RADIUS * 1.7, "{nearest}");
}

#[test]
fn who_is_too_large_or_outside_is_told_once() {
    let mut scene = Scene::new();
    let giant = scene.figure("Giant", Vec3::ZERO);
    scene.0.get_mut::<Collider3D>(giant).unwrap().radius = 0.8;
    let order = scene.walker(giant).move_to(Vec3::X * 4.0, 0.0);
    assert!(!scene.wait(giant, order, 60).0);
    let order = scene.walker(giant).move_to(Vec3::X * 4.0, 0.0);
    assert!(!scene.wait(giant, order, 60).0);
    let problems = scene.problems();
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("radius 0.8 and height 1.8"), "{problems:?}");
}

#[test]
fn a_figure_goes_around_water_that_rises() {
    let mut scene = Scene::new();
    // A basin 1 metre deep with a wall around it would be the same. Here the floor itself lies under water.
    let lake = scene.entity("Lake", Vec3::new(0.0, 0.3, 3.0));
    scene.0.add(lake, Water3D { size: Vec3::new(4.0, 1.0, 14.0), ..Default::default() });
    let hero = scene.figure("Hero", Vec3::new(-5.0, 0.0, 3.0));
    let order = scene.walker(hero).move_to(Vec3::new(5.0, 0.0, 3.0), 0.0);
    let (there, _, places) = scene.wait(hero, order, 900);
    assert!(there && places.iter().all(|place| place.z > 2.0), "it wades through 30 cm");

    scene.0.set_spatial(lake, Spatial::D3(Transform3D::at(Vec3::new(0.0, 0.9, 3.0))));
    scene.run(5);
    let order = scene.walker(hero).move_to(Vec3::new(-5.0, 0.0, 3.0), 0.0);
    let (there, _, places) = scene.wait(hero, order, 900);
    // Both ends of the lake are seven metres away.
    let farthest = places.iter().fold([0.0_f32; 2], |far, place| [far[0].min(place.z), far[1].max(place.z)]);
    assert!(there && (farthest[0] < -4.0 || farthest[1] > 10.0), "90 cm are too deep, {there} {farthest:?}");
}

#[test]
fn a_body_that_lies_on_the_way_is_gone_around() {
    let mut scene = Scene::new();
    let stone = scene.block("Stone", Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 2.0, 4.0));
    scene.0.add(stone, crate::physics3d::RigidBody3D { mass: Some(5000.0), ..Default::default() });
    let hero = scene.figure("Hero", Vec3::new(-5.0, 0.0, 0.0));
    scene.run(300);
    let before = scene.at(stone);
    let order = scene.walker(hero).move_to(Vec3::new(5.0, 0.0, 0.0), 0.0);
    let (there, _, places) = scene.wait(hero, order, 900);
    assert!(there && places.iter().any(|place| place.z.abs() > 2.0));
    assert!(scene.at(stone).distance(before) < 0.01, "nobody pushed it");
}

#[test]
fn a_figure_falls_and_one_without_a_body_walks_too() {
    let mut scene = Scene::new();
    let hero = scene.figure("Hero", Vec3::new(3.0, 3.0, 0.0));
    let ghost = scene.entity("Ghost", Vec3::new(-6.0, 0.0, 0.0));
    scene.0.add(ghost, NavMeshAgent3D::default());
    scene.block("Step", Vec3::new(0.0, 0.1, 0.0), Vec3::new(4.0, 0.2, 4.0));
    scene.run(60);
    assert!(scene.at(hero).y.abs() < 0.05, "{}", scene.at(hero));
    let order = scene.walker(ghost).move_to(Vec3::new(0.0, 0.2, 0.0), 0.0);
    assert!(scene.wait(ghost, order, 600).0);
    assert!((scene.at(ghost).y - 0.2).abs() < 0.01, "it went up the step, {}", scene.at(ghost));
}

#[test]
fn going_back_to_a_snapshot_goes_on_the_same_way() {
    let mut scene = Scene::new();
    scene.block("Wall", Vec3::new(0.0, 1.5, 2.0), Vec3::new(1.0, 3.0, 20.0));
    let gate = scene.block("Gate", Vec3::new(0.0, 1.5, -10.0), Vec3::new(1.0, 3.0, 4.0));
    let walkers: Vec<_> = (0..4).map(|n| scene.figure("Walker", Vec3::new(-6.0, 0.0, n as f32 * 1.5))).collect();
    for id in &walkers {
        let z = scene.at(*id).z;
        scene.walker(*id).move_to(Vec3::new(6.0, 0.0, z), 0.5);
    }
    scene.run(70);
    let codecs = standard_snapshot_codecs(None).unwrap();
    // The gate goes between two ticks, so its change is only in the snapshot.
    scene.0.destroy(gate);
    let snapshot = scene.0.snapshot(&codecs).unwrap();
    let mut runs = Vec::new();
    for _ in 0..2 {
        scene.0.restore(&snapshot, &codecs).unwrap();
        assert_eq!(scene.0.snapshot(&codecs).unwrap(), snapshot);
        let places: Vec<_> = (0..700)
            .map(|_| {
                scene.run(1);
                walkers.iter().map(|id| scene.at(*id).to_array().map(f32::to_bits)).collect::<Vec<_>>()
            })
            .collect();
        runs.push(places);
    }
    assert_eq!(runs[0], runs[1]);
    assert!(walkers.iter().all(|id| scene.at(*id).x > 4.0));
}

#[test]
fn a_turn_ends_where_it_looks() {
    let degrees = |n: i32| Quat::from_rotation_y((n as f32).to_radians());
    let ahead = |turn: Quat| flat(turn * Vec3::NEG_Z);
    for (from, to) in [(0, 30), (0, -90), (170, -170), (20, 200)] {
        let whole = turn(ahead(degrees(from)), ahead(degrees(to)), 4.0) * degrees(from);
        assert!(ahead(whole).distance(ahead(degrees(to))) < 0.1, "{from} to {to}");
        let part = turn(ahead(degrees(from)), ahead(degrees(to)), 0.1);
        let radians = 2.0 * part.y.abs().asin();
        assert!((radians - 0.1).abs() < 1.0e-4, "{radians}");
    }
    assert_eq!(turn(Vec2::ZERO, Vec2::X, 1.0), Quat::IDENTITY);
}
