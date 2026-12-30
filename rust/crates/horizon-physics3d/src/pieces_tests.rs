//! Walls, crates and pots that are cut into pieces and then hit, dropped, blown up, saved and mended.

use glam::{Quat, Vec3};
use horizon_blockout3d::pieces::{Cutting, Pattern, cut, serial};
use horizon_blockout3d::{BlockShape, BlockSpec};
use horizon_scene::{EntityId, Spatial, World};

use crate::pose::{Pose3D, world_pose};
use crate::*;

const DT: f32 = 1.0 / 60.0;
const GRAVITY: Vec3 = Vec3::new(0.0, -9.81, 0.0);
const STONE: f32 = 1500.0;

#[test]
fn a_debris_budget_releases_pending_chunks_in_later_ticks() {
    let mut yard = Yard::new();
    let wall = yard.breakable(Vec3::Y * 4.0, Vec3::splat(2.0), Vec3::ONE, 20, Pattern::Lumps);
    yard.physics.sync(&yard.world);
    yard.physics.shatter(wall, None, None);
    let state = yard.physics.state_mut();
    let before = state.sim.bodies.len();
    state.break_things_with_limit(DT, GRAVITY, Some(2));
    let first = state.sim.bodies.len();
    assert_eq!(first - before, 2);
    state.break_things_with_limit(DT, GRAVITY, Some(2));
    assert_eq!(state.sim.bodies.len() - first, 2);
    for _ in 0..20 {
        let before = state.sim.bodies.len();
        state.break_things_with_limit(DT, GRAVITY, Some(2));
        assert!(state.sim.bodies.len() - before <= 2);
    }
    assert!(state.sim.bodies.len() > first + 2);
}

#[derive(Default)]
struct Yard {
    world: World,
    physics: Physics3D,
    keys: u8,
}

impl Yard {
    /// With a ground whose top is at zero.
    fn new() -> Self {
        let mut yard = Self::default();
        let ground = yard.put("ground", Vec3::new(0.0, -0.5, 0.0), Vec3::ONE);
        yard.world.add(ground, Collider3D { size: Vec3::new(WIDE, 1.0, WIDE), ..Default::default() });
        yard
    }

    fn put(&mut self, name: &str, position: Vec3, scale: Vec3) -> EntityId {
        let id = self.world.spawn(name);
        self.world.set_spatial(id, Spatial::D3(Pose3D { position, scale, ..Default::default() }));
        id
    }

    /// A box that breaks, with its middle at `position`.
    fn breakable(&mut self, position: Vec3, size: Vec3, scale: Vec3, pieces: u32, pattern: Pattern) -> EntityId {
        self.keys += 1;
        let key = ShapeKey([self.keys; 32]);
        self.physics.shapes_mut().insert(key, cut_box(size, scale, pieces, pattern));
        let id = self.put("breakable", position, scale);
        self.world.add(id, Collider3D { size, ..Default::default() });
        self.physics.set_breakable(id, &stone(key));
        id
    }

    fn wall(&mut self) -> EntityId {
        self.breakable(Vec3::new(0.0, 1.0, 0.0), Vec3::new(3.0, 2.0, 0.3), Vec3::ONE, 64, Pattern::Lumps)
    }

    fn ball(&mut self, position: Vec3, velocity: Vec3, mass: f32) -> EntityId {
        let id = self.put("ball", position, Vec3::ONE);
        self.world.add(id, RigidBody3D { mass: Some(mass), velocity, ..Default::default() });
        let radius = 0.25;
        self.world.add(id, Collider3D { shape: ColliderShape3D::Sphere, radius, ..Default::default() });
        id
    }

    fn step(&mut self) {
        self.physics.sync(&self.world);
        self.physics.step(DT, GRAVITY);
        self.physics.write_back(&mut self.world);
    }

    fn steps(&mut self, count: usize) {
        (0..count).for_each(|_| self.step());
    }

    fn places(&self, id: EntityId) -> Vec<PiecePlace3D> {
        let mut places = Vec::new();
        self.physics.pieces(id, &mut places);
        places
    }

    fn encoded(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.physics.encode(&mut bytes);
        bytes
    }

    /// Of all bodies that move, in joules, with how high they are.
    fn energy(&self) -> f32 {
        let bodies = &self.physics.state().sim.bodies;
        let of = |(_, body): (_, &rapier3d::dynamics::RigidBody)| {
            body.kinetic_energy() + body.mass() * 9.81 * body.center_of_mass().y
        };
        bodies.iter().filter(|(_, body)| body.is_dynamic()).map(of).sum()
    }

    /// Where everything loose is that has a corner more than `by` metres in the ground, and how fast it goes. What a blast has
    /// thrown over the edge of the ground, a hundred metres away, may fall.
    fn sunk(&self, by: f32) -> Vec<[Vec3; 2]> {
        let sim = &self.physics.state().sim;
        let bodies = sim.colliders.iter().filter_map(|(_, one)| Some((one.compute_aabb(), sim.bodies.get(one.parent()?)?)));
        let over = |space: &rapier3d::geometry::Aabb| space.mins.x.abs().max(space.mins.z.abs()) < WIDE * 0.5 - 2.0;
        let deep = bodies.filter(|(space, _)| -space.mins.y > by && over(space));
        deep.map(|(space, body)| [convert::vec3(space.mins), convert::vec3(body.linvel())]).collect()
    }

    /// The highest corner of what is loose of a thing.
    fn top(&self, id: EntityId) -> f32 {
        let state = self.physics.state();
        let colliders = state.breakables[&id].colliders().filter_map(|(handle, _)| state.sim.colliders.get(handle));
        colliders.map(|collider| collider.compute_aabb().maxs.y).fold(f32::NEG_INFINITY, f32::max)
    }

    /// How many bodies the solver works on.
    fn moving(&self) -> usize {
        self.physics.state().sim.islands.active_bodies().count()
    }

    /// Where every loose thing is that touches nothing which stands on the ground in the end.
    fn hanging(&self) -> Vec<Vec3> {
        let sim = &self.physics.state().sim;
        let of = |collider| sim.colliders.get(collider).and_then(|one: &rapier3d::geometry::Collider| one.parent());
        let pairs: Vec<_> =
            sim.narrow.contact_pairs().filter(|pair| pair.has_any_active_contact()).map(|pair| [of(pair.collider1), of(pair.collider2)]).collect();
        let is_loose = |body: &Option<rapier3d::dynamics::RigidBodyHandle>| {
            body.and_then(|body| sim.bodies.get(body)).is_some_and(|body| body.is_dynamic())
        };
        let mut stands = std::collections::BTreeSet::new();
        loop {
            let before = stands.len();
            for [a, b] in &pairs {
                for (one, other) in [(a, b), (b, a)] {
                    if is_loose(one) && (!is_loose(other) || stands.contains(&other.map(|body| body.into_raw_parts()))) {
                        stands.insert(one.map(|body| body.into_raw_parts()));
                    }
                }
            }
            if stands.len() == before {
                break;
            }
        }
        let loose = sim.bodies.iter().filter(|(_, body)| body.is_dynamic());
        loose.filter(|(body, _)| !stands.contains(&Some(body.into_raw_parts()))).map(|(_, body)| convert::vec3(body.center_of_mass())).collect()
    }

    /// How fast each loose part of a thing goes that isn't at rest.
    fn awake(&self, id: EntityId) -> Vec<f32> {
        let state = self.physics.state();
        let bodies = state.breakables[&id].loose().filter_map(|(_, body)| state.sim.bodies.get(body));
        bodies.filter(|body| !body.is_sleeping()).map(|body| body.linvel().length()).collect()
    }
}

/// Metres from one edge of the ground to the other.
const WIDE: f32 = 200.0;

/// What a box breaks into.
pub fn cut_box(size: Vec3, scale: Vec3, pieces: u32, pattern: Pattern) -> ShapeData {
    let mesh = BlockSpec { shape: BlockShape::Box, size }.mesh();
    let cut = cut(&mesh, &Cutting { pieces, seed: 7, pattern, scale, ..Default::default() }, &serial).expect("a box can be cut");
    let pieces = cut.pieces.iter().map(|piece| Fragment3D {
        points: piece.hull.points.clone(),
        triangles: piece.hull.triangles.clone(),
        middle: piece.middle,
        volume: piece.volume,
        length: piece.length,
    });
    let bonds = cut.bonds.iter().map(|bond| Bond3D { pieces: bond.pieces, area: bond.area, middle: bond.middle });
    ShapeData::Fragments(Fragments3D { pieces: pieces.collect(), bonds: bonds.collect(), scale })
}

fn stone(pieces: ShapeKey) -> Breakable3DSetup {
    Breakable3DSetup { pieces, toughness: STONE, density: 2400.0, friction: 0.7, restitution: 0.05, span: 0.0, stays: 0.0, anchored: vec![] }
}

#[test]
fn a_ball_breaks_a_wall_and_flies_on() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    let ball = yard.ball(Vec3::new(0.0, 1.2, 3.0), Vec3::new(0.0, 0.0, -20.0), 80.0);
    let mut energy = f32::INFINITY;
    let mut broke = None;
    for tick in 0..30 {
        let before = yard.energy();
        yard.step();
        if let Some(one) = yard.physics.breaks().first() {
            assert_eq!((one.entity, one.by), (wall, Some(ball)));
            assert!(one.point.distance(Vec3::new(0.0, 1.2, 0.15)) < 0.1, "{one:?}");
            broke = Some(tick);
            energy = before;
            break;
        }
        assert!(!yard.physics.is_broken(wall));
    }
    let broke = broke.expect("the ball hits the wall");
    assert!((6..10).contains(&broke), "in tick {broke}");
    let whole = yard.places(wall).len();
    let stand = |yard: &Yard| yard.places(wall).iter().filter(|p| p.position == Vec3::new(0.0, 1.0, 0.0)).count();
    assert!(yard.world.get::<RigidBody3D>(ball).unwrap().velocity.z < -2.0, "it goes on into the wall");
    // What has come loose was high up already, and that isn't counted in the energy from before.
    let high: f32 = 3.0 * 2.0 * 0.3 * 2400.0 * 9.81;
    for _ in 0..600 {
        yard.step();
        assert!(yard.energy() < energy + high, "{} of {energy}", yard.energy());
        assert_eq!(yard.sunk(0.05), [[Vec3::ZERO; 2]; 0]);
    }
    let standing = stand(&yard);
    assert!(standing > whole / 5 && standing < whole, "{standing} of {whole} pieces stand");
    // The ball doesn't, nothing stops a ball that rolls.
    assert_eq!(yard.awake(wall), [0.0; 0], "after ten seconds every piece lies still");
}

#[test]
fn nothing_jumps_when_a_thing_breaks() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    yard.step();
    // Hard enough for all bonds, and too weak to move anything far.
    yard.physics.shatter(wall, Some(Vec3::new(0.0, 1.0, 0.15)), Some(3000.0));
    yard.step();
    assert!(yard.physics.is_broken(wall));
    let home = Vec3::new(0.0, 1.0, 0.0);
    let fastest = 3000.0 / LIGHT;
    for place in yard.places(wall).iter().filter(|place| place.size > 0.0) {
        assert!(place.position.distance(home) < fastest * DT, "{place:?}");
    }
}

#[test]
fn it_breaks_without_a_place_and_a_number() {
    for scale in [1.0, 0.3, 4.0] {
        let mut yard = Yard::new();
        let wall = yard.breakable(Vec3::new(0.0, scale, 0.0), Vec3::new(3.0, 2.0, 0.3), Vec3::splat(scale), 32, Pattern::Lumps);
        yard.step();
        yard.physics.shatter(wall, None, None);
        yard.step();
        let one = *yard.physics.breaks().first().expect("it breaks");
        assert!(one.point.distance(Vec3::new(0.0, scale, 0.0)) < 0.01 * scale && one.by.is_none(), "{one:?}");
        assert!(one.impulse.is_finite() && one.impulse > 0.0, "{one:?}");
        assert_eq!(yard.physics.broken_share(wall), 1.0, "all of it falls apart");
        yard.steps(120);
        // It was two metres high at a scale of one. A piece from the bottom has nowhere to fall, so not all of them get lower.
        let top = yard.top(wall) / scale;
        assert!(top < 1.2, "a heap is left and no wall, {top} at a scale of {scale}");
    }
}

/// Kilograms of a small piece of the wall.
const LIGHT: f32 = 5.0;

#[test]
fn a_soft_touch_breaks_nothing() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    yard.ball(Vec3::new(0.0, 1.2, 0.6), Vec3::new(0.0, 0.0, -0.9), 80.0);
    yard.ball(Vec3::new(1.0, 1.2, 0.6), Vec3::new(0.0, 0.0, -8.0), 0.05);
    yard.steps(120);
    assert!(!yard.physics.is_broken(wall));
    assert!(yard.physics.state().breakables.len() == 1 && yard.physics.breaks().is_empty());
}

#[test]
fn a_crate_that_falls_breaks_and_its_largest_part_is_the_crate() {
    let mut yard = Yard::new();
    let id = yard.breakable(Vec3::new(0.0, 6.0, 0.0), Vec3::ONE, Vec3::ONE, 24, Pattern::Splinters);
    yard.world.add(id, RigidBody3D { mass: Some(40.0), ..Default::default() });
    let (mut broke, mut mass) = (false, 0.0);
    for _ in 0..180 {
        yard.step();
        if !broke && yard.physics.is_broken(id) {
            broke = true;
            mass = yard.physics.state().sim.bodies.iter().map(|(_, body)| body.mass()).sum();
            assert!(yard.world.get::<RigidBody3D>(id).unwrap().velocity.length() < 12.0);
        }
    }
    assert!(broke, "it fell for more than five metres");
    let dust: f32 = 40.0 * 0.2;
    assert!(mass > 40.0 - dust && mass < 41.0, "{mass} kg of 40");
    let body = yard.physics.state().records[&id].body.unwrap();
    let body = &yard.physics.state().sim.bodies[body];
    let pose = world_pose(&yard.world, id).unwrap();
    assert!(pose.position.distance(convert::vec3(body.translation())) < 1e-5);
    assert!(yard.places(id).iter().any(|place| place.position.distance(pose.position) < 1e-5));
    assert_eq!(yard.sunk(0.05), [[Vec3::ZERO; 2]; 0]);
}

#[test]
fn equal_blows_give_equal_pieces_and_a_saved_game_goes_on_the_same() {
    let run = |saved: bool| {
        let mut yard = Yard::new();
        let wall = yard.wall();
        yard.physics.set_breakable(wall, &Breakable3DSetup { span: 0.5, ..stone(ShapeKey([yard.keys; 32])) });
        yard.ball(Vec3::new(0.3, 1.2, 3.0), Vec3::new(0.0, 0.0, -20.0), 80.0);
        yard.steps(40);
        assert!(yard.physics.is_broken(wall));
        yard.physics.shatter(wall, Some(Vec3::new(1.0, 0.5, 0.1)), Some(800.0));
        if saved {
            let bytes = yard.encoded();
            let shapes = yard.physics.shapes().clone();
            yard.physics = Physics3D::new();
            assert!(yard.physics.decode(&bytes, &ShapeRegistry::default()).is_err(), "it lacks the pieces");
            yard.physics.decode(&bytes, &shapes).unwrap();
            assert_eq!(yard.encoded(), bytes);
        }
        yard.steps(200);
        (yard.encoded()[24..].to_vec(), yard.places(wall))
    };
    let once = run(false);
    assert!(once == run(false), "two runs differ");
    assert!(once == run(true), "it goes on in another way after it was saved");
}

/// A slab that lies on something at both ends, and how many chunks of it come loose in each tick after a blow to its middle.
fn slab(span: f32) -> (Yard, EntityId, Vec<(u32, f32)>) {
    let mut yard = Yard::new();
    for side in [-1.0, 1.0] {
        let post = yard.put("post", Vec3::new(side * 1.8, 1.0, 0.0), Vec3::ONE);
        yard.world.add(post, Collider3D { size: Vec3::new(0.4, 2.0, 2.0), ..Default::default() });
    }
    let slab = yard.breakable(Vec3::new(0.0, 2.1, 0.0), Vec3::new(4.0, 0.2, 2.0), Vec3::ONE, 96, Pattern::Lumps);
    let key = ShapeKey([yard.keys; 32]);
    yard.physics.set_breakable(slab, &Breakable3DSetup { span, ..stone(key) });
    yard.steps(2);
    yard.physics.shatter(slab, Some(Vec3::new(0.0, 2.2, 0.0)), Some(700.0));
    let mut loose = Vec::new();
    for _ in 0..180 {
        yard.step();
        let breaks = yard.physics.breaks().iter().filter(|one| one.entity == slab);
        loose.push(breaks.fold((0, 0.0), |(chunks, impulse), one| (chunks + one.chunks, impulse + one.impulse)));
    }
    (yard, slab, loose)
}

#[test]
fn what_has_lost_its_support_gives_way_a_moment_later() {
    let (yard, id, loose) = slab(0.2);
    assert!(loose[0].0 > 0 && loose[0].1 > 0.0, "the blow makes a hole at once");
    let later: Vec<usize> = (1..loose.len()).filter(|tick| loose[*tick].0 > 0).collect();
    println!("{} chunks at once, then in ticks {later:?}: {:?}", loose[0].0, later.iter().map(|t| loose[*t].0).collect::<Vec<_>>());
    let first = *later.first().expect("the rest around the hole gives way");
    assert!((15..30).contains(&first), "in tick {first}");
    assert!(later.iter().all(|tick| loose[*tick].1 == 0.0), "nothing hit it again");
    // What lies on the posts stays there.
    let whole = Vec3::new(0.0, 2.1, 0.0);
    let stands = yard.places(id).iter().filter(|place| place.position == whole).count();
    assert!(stands > 4, "{stands} chunks are left on the posts");
    assert_eq!(yard.sunk(0.05), [[Vec3::ZERO; 2]; 0]);
    assert_eq!(slab(0.2).0.encoded()[24..], yard.encoded()[24..], "two runs differ");
}

#[test]
fn what_holds_itself_does_not_give_way() {
    let (.., loose) = slab(0.0);
    assert!(loose[0].0 > 0 && loose[1..].iter().all(|(chunks, _)| *chunks == 0), "{loose:?}");
}

#[test]
fn a_chip_off_a_corner_leaves_the_rest_of_a_wall_alone() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    yard.physics.set_breakable(wall, &Breakable3DSetup { span: 0.5, ..stone(ShapeKey([yard.keys; 32])) });
    yard.steps(2);
    yard.physics.shatter(wall, Some(Vec3::new(1.5, 2.0, 0.15)), Some(400.0));
    yard.steps(120);
    let places = yard.places(wall);
    let gone = places.iter().filter(|place| place.position != Vec3::new(0.0, 1.0, 0.0)).count();
    assert!(gone > 0 && gone < places.len() / 4, "{gone} of {} chunks are gone", places.len());
}

/// The same blast gives a large wall more than a small one, in newton seconds of the whole.
#[test]
fn an_explosion_tells_how_much_a_thing_got() {
    let gets = |size: Vec3| {
        let mut yard = Yard::new();
        let wall = yard.breakable(Vec3::new(0.0, size.y * 0.5, 0.0), size, Vec3::ONE, 32, Pattern::Lumps);
        yard.step();
        assert_eq!(yard.physics.broken_share(wall), 0.0);
        yard.physics.explode(Vec3::new(0.0, size.y * 0.5, 2.0), 20.0, 8000.0);
        yard.step();
        let share = yard.physics.broken_share(wall);
        assert!(share > 0.0 && share <= 1.0, "{share}");
        yard.physics.breaks().iter().find(|one| one.entity == wall).expect("it breaks").impulse
    };
    let (large, small) = (gets(Vec3::new(3.0, 2.0, 0.3)), gets(Vec3::new(1.0, 1.0, 0.3)));
    // Six square metres and one, two metres away from the blast, where four fifths of it are left.
    assert!(large > 3.0 * small && large < 6.0 * small, "{large} {small}");
    assert!(small > 8000.0 * 0.7 && small < 8000.0 * 0.95, "{small}");
}

#[test]
fn twice_in_one_tick_and_again_later() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    yard.step();
    for _ in 0..2 {
        yard.physics.shatter(wall, Some(Vec3::new(0.0, 1.5, 0.15)), Some(2500.0));
    }
    yard.physics.explode(Vec3::new(1.0, 1.0, 1.0), 4.0, 4000.0);
    yard.step();
    let first = yard.physics.breaks().len();
    assert!(first >= 1);
    for tick in 0..40 {
        yard.physics.explode(Vec3::new(tick as f32 * 0.1 - 2.0, 0.2, 0.3), 3.0, 6000.0);
        yard.physics.shatter(wall, Some(Vec3::new(0.0, 0.2, 0.0)), Some(1.0e5));
        yard.physics.shatter(wall, Some(Vec3::NAN), Some(1.0e5));
        yard.physics.shatter(wall, Some(Vec3::ZERO), Some(f32::INFINITY));
        yard.physics.explode(Vec3::ZERO, 0.0, 10.0);
        yard.step();
        let bodies = &yard.physics.state().sim.bodies;
        assert!(bodies.iter().all(|(_, body)| body.linvel().length() < 60.0 && body.translation().is_finite()));
    }
    yard.steps(300);
    assert_eq!(yard.sunk(0.05), [[Vec3::ZERO; 2]; 0]);
}

#[test]
fn mirrored_stretched_and_thin_things_break_too() {
    let cases = [
        // A pane, thinner than a block may be itself.
        (Vec3::ONE, Vec3::new(1.0, 1.0, 0.004), Pattern::Shards, 5000.0),
        (Vec3::ONE, Vec3::new(-1.0, 1.0, 1.0), Pattern::Lumps, 5000.0),
        (Vec3::ONE, Vec3::new(-2.0, 0.5, 3.0), Pattern::Splinters, 5000.0),
        (Vec3::splat(0.2), Vec3::ONE, Pattern::Lumps, 5000.0),
        // A hundred tonnes in pieces of two square metres, which nothing less than a lorry breaks.
        (Vec3::new(20.0, 4.0, 0.5), Vec3::ONE, Pattern::Crumbs, 1.0e5),
    ];
    for (size, scale, pattern, impulse) in cases {
        let mut yard = Yard::new();
        let high = (size * scale).abs();
        let id = yard.breakable(Vec3::new(0.0, high.y * 0.5, 0.0), size, scale, 40, pattern);
        yard.step();
        yard.physics.shatter(id, Some(Vec3::new(0.0, high.y * 0.5, high.z * 0.5)), Some(impulse));
        yard.step();
        assert!(yard.physics.is_broken(id), "{size} {scale}");
        let there = yard.places(id).iter().filter(|place| place.size > 0.0).count();
        let shapes = yard.physics.state().breakables[&id].colliders().count();
        assert_eq!(there, shapes, "{size} {scale}: each piece that is there has a collider");
        yard.steps(300);
        assert_eq!(yard.sunk(0.06), [[Vec3::ZERO; 2]; 0], "{size} {scale}");
    }
}

#[test]
fn what_is_mended_is_whole_and_what_is_removed_leaves_nothing() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    let count = |yard: &Yard| {
        let sim = &yard.physics.state().sim;
        (sim.colliders.len(), sim.bodies.len(), yard.physics.state().owners.len())
    };
    yard.step();
    let whole = count(&yard);
    yard.physics.shatter(wall, Some(Vec3::new(0.0, 1.5, 0.15)), Some(2500.0));
    yard.steps(5);
    assert!(count(&yard) > whole);
    yard.physics.mend(wall);
    yard.step();
    assert_eq!(count(&yard), whole);
    assert!(!yard.physics.is_broken(wall));
    yard.physics.shatter(wall, Some(Vec3::new(0.0, 1.5, 0.15)), Some(2500.0));
    yard.steps(5);
    assert!(yard.physics.is_broken(wall));
    yard.world.destroy(wall);
    yard.step();
    assert_eq!(count(&yard), (1, 0, 1), "only the ground is left");
}

#[test]
fn what_stands_goes_along_when_the_thing_is_moved() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    yard.step();
    yard.physics.shatter(wall, Some(Vec3::new(1.4, 1.9, 0.15)), Some(600.0));
    yard.steps(2);
    assert!(yard.physics.is_broken(wall));
    let pose = Pose3D { position: Vec3::new(5.0, 1.0, 5.0), rotation: Quat::from_rotation_y(1.0), ..Default::default() };
    yard.world.set_spatial(wall, Spatial::D3(pose));
    yard.steps(2);
    let there = yard.places(wall).iter().filter(|place| place.position == pose.position).count();
    assert!(there > 10, "{there} pieces went along");
    let hit = yard.physics.raycast(Vec3::new(5.0, 1.0, 5.0) + pose.rotation * Vec3::Z * 3.0, pose.rotation * Vec3::NEG_Z, 5.0, Filter::default());
    assert_eq!(hit.map(|hit| hit.entity), Some(wall));
}

#[test]
fn loose_pieces_go_after_their_time_and_get_smaller_first() {
    let mut yard = Yard::new();
    let wall = yard.wall();
    let key = yard.physics.state().breakables.keys().next().copied().map(|_| ShapeKey([1; 32])).unwrap();
    yard.physics.set_breakable(wall, &Breakable3DSetup { stays: 1.0, ..stone(key) });
    yard.step();
    yard.physics.shatter(wall, Some(Vec3::new(0.0, 1.8, 0.15)), Some(1500.0));
    let mut between = false;
    for _ in 0..1200 {
        yard.step();
        between |= yard.places(wall).iter().any(|place| place.size > 0.01 && place.size < 0.99);
    }
    assert!(between, "they get smaller before they are gone");
    assert_eq!(yard.physics.state().sim.bodies.len(), 0);
    assert!(yard.places(wall).iter().any(|place| place.size == 1.0), "what stands stays");
}

#[test]
fn anchored_pieces_stay_whatever_hits_the_thing() {
    // It hangs in the air, and only its two upper corners hold it.
    let mut yard = Yard::new();
    let wall = yard.breakable(Vec3::new(0.0, 4.0, 0.0), Vec3::new(3.0, 2.0, 0.3), Vec3::ONE, 40, Pattern::Lumps);
    let corners = [Vec3::new(-1.45, 0.95, 0.0), Vec3::new(1.45, 0.95, 0.0)];
    yard.physics.set_breakable(wall, &Breakable3DSetup { anchored: corners.to_vec(), ..stone(ShapeKey([yard.keys; 32])) });
    yard.step();
    yard.physics.shatter(wall, None, None);
    yard.steps(120);
    let standing = yard.physics.state().breakables[&wall].standing().to_vec();
    assert!((1..=2).contains(&standing.len()), "{} pieces stand", standing.len());
    let share = yard.physics.broken_share(wall);
    assert!(share > 0.9 && share < 1.0, "{share}");
    // An explosion right there doesn't take them either.
    yard.physics.explode(Vec3::new(-1.4, 4.9, 0.4), 3.0, 50_000.0);
    yard.steps(60);
    assert_eq!(yard.physics.state().breakables[&wall].standing(), standing);
}

/// Three walls in one heap, each in 80 pieces of another kind.
fn heap(yard: &mut Yard) -> Vec<EntityId> {
    let place = |number: usize| Vec3::new(0.0, 1.5, number as f32 * 1.2);
    let kinds = [Pattern::Lumps, Pattern::Splinters, Pattern::Crumbs].into_iter().enumerate();
    let walls: Vec<_> = kinds.map(|(number, kind)| yard.breakable(place(number), Vec3::new(4.0, 3.0, 0.4), Vec3::ONE, 80, kind)).collect();
    yard.step();
    walls.iter().for_each(|wall| yard.physics.shatter(*wall, None, None));
    walls
}

#[test]
fn a_heap_comes_to_rest() {
    let mut yard = Yard::new();
    let walls = heap(&mut yard);
    yard.steps(20 * 60);
    // Nothing of it costs anything after 20 seconds, nothing went through the ground for that, and nothing hangs in the air.
    assert_eq!(yard.moving(), 0);
    assert_eq!(yard.sunk(0.05), Vec::<[Vec3; 2]>::new());
    assert_eq!(yard.hanging(), Vec::<Vec3>::new());

    // Half of the heap is gone, and what lay on it falls and comes to rest again.
    yard.world.destroy(walls[0]);
    yard.steps(2);
    assert!(yard.moving() > 0, "what lay on it wakes");
    yard.steps(20 * 60);
    assert_eq!((yard.moving(), yard.hanging()), (0, vec![]));

    // And what is hit wakes too.
    yard.ball(Vec3::new(0.0, 1.5, -4.0), Vec3::new(0.0, 0.0, 12.0), 200.0);
    yard.steps(60);
    assert!(yard.moving() > 1, "{} move", yard.moving());
}

/// `cargo test --release -p horizon-physics3d what_breaking_costs -- --ignored --nocapture`
#[test]
#[ignore = "it measures"]
fn what_breaking_costs() {
    for pieces in [64, 200] {
        let mut yard = Yard::new();
        let wall = yard.breakable(Vec3::new(0.0, 2.0, 0.0), Vec3::new(6.0, 4.0, 0.4), Vec3::ONE, pieces, Pattern::Lumps);
        yard.ball(Vec3::new(0.0, 2.0, 3.0), Vec3::new(0.0, 0.0, -20.0), 200.0);
        let (mut calm, mut times) = (Vec::new(), Vec::new());
        for _ in 0..240 {
            let start = std::time::Instant::now();
            yard.step();
            let took = start.elapsed().as_secs_f64() * 1000.0;
            if yard.physics.is_broken(wall) { times.push(took) } else { calm.push(took) }
        }
        let first = times[0];
        times.sort_by(f64::total_cmp);
        println!(
            "{pieces} pieces: {:.3} ms whole, {first:.3} ms in the tick it breaks, {:.3} ms in the middle, {:.3} ms at most",
            calm[calm.len() / 2],
            times[times.len() / 2],
            times[times.len() - 1],
        );
    }
}
