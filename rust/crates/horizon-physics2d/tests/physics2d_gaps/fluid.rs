//! Fluid particles collide with one another and with the map and pile up in whatever they are
//! poured into.
//! C#: `Pass1PhysicsImprovementsTests` (the two basins) and `Pass6PhysicsAndCoreTests` (the grid
//! and the hash).

use glam::Vec2;
use horizon_physics2d::{BodyKind, ParticleState2D, PhysicsWorld};

use crate::common::*;

const STEP_120: f32 = 1.0 / 120.0;
const STEP_240: f32 = 1.0 / 240.0;
const GRAVITY: f32 = 1200.0;

fn drop_at(x: f32, y: f32) -> ParticleState2D {
    ParticleState2D {
        position: Vec2::new(x, y),
        velocity: Vec2::ZERO,
        life: 1.0,
        rate: 1.0,
    }
}

/// The floor from -800 to 800 with its top at -300, and two walls 10 wide at 400 and 640 that go
/// up `wall_height` from it, the basin, and a group of fluid that is not told to die.
fn basin(wall_height: f32) -> (PhysicsWorld, usize) {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-800.0, -350.0),
        Vec2::new(1600.0, 50.0),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(400.0, -300.0),
        Vec2::new(10.0, wall_height),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(640.0, -300.0),
        Vec2::new(10.0, wall_height),
    );

    let group = world.create_fluid_particle_group(2048);
    let fluid = world.fluid_group_mut(group).unwrap();
    fluid.set_radius(3.0);
    fluid.set_friction(1.0);
    fluid.set_max_life(0.0);
    fluid.set_max_age(1000.0);
    fluid.set_gravity(Vec2::new(0.0, -GRAVITY));
    (world, group)
}

/// Six pours of a hundred, a little apart, then a couple of seconds to settle.
fn pour(world: &mut PhysicsWorld, group: usize, dt: f32, drops: usize, go: usize) {
    let settle_ticks = (0.4 / dt).round() as usize;
    for _ in 0..drops / go {
        let batch: Vec<ParticleState2D> = (0..go)
            .map(|i| {
                drop_at(
                    470.0 + (i % 20) as f32 * 5.0,
                    -260.0 + (i / 20) as f32 * 5.0,
                )
            })
            .collect();
        world.fluid_group_mut(group).unwrap().add(&batch);
        step(world, settle_ticks, dt);
    }
    step(world, (2.5 / dt).round() as usize, dt);
}

/// C#: `Pass1PhysicsImprovementsTests.Fluid_poured_into_thin_walled_basin_stays_contained_and_lies_level`
#[test]
fn fluid_poured_into_thin_walled_basin_stays_contained_and_lies_level() {
    let drops = 600;
    let (mut world, group) = basin(160.0);
    pour(&mut world, group, STEP_120, drops, 100);

    let fluid = world.fluid_group(group).unwrap();
    assert!(fluid.last_step_used_dense_grid());
    assert!(fluid.last_pair_count() > 0);
    assert!(fluid.last_close_pair_count() <= fluid.last_pair_count());
    assert!(
        fluid.len() >= drops - 12,
        "expected at least {} live particles, got {}",
        drops - 12,
        fluid.len()
    );

    let (mut inside, mut left_out, mut right_out) = (0, 0, 0);
    let (mut lowest, mut highest) = (f32::MAX, f32::MIN);
    for drop in fluid.particles() {
        if drop.position.x < 405.0 {
            left_out += 1;
            continue;
        }
        if drop.position.x > 645.0 {
            right_out += 1;
            continue;
        }
        inside += 1;
        lowest = lowest.min(drop.position.y);
        highest = highest.max(drop.position.y);
    }
    assert!(
        inside >= drops - 12,
        "expected at least {} inside the basin, got {inside} (live {}, left {left_out}, right {right_out})",
        drops - 12,
        fluid.len()
    );
    assert!(
        lowest > -302.0,
        "lowest particle fell below the floor: {lowest}"
    );
    assert!(
        highest - lowest < 120.0,
        "the surface did not lie level: {} high",
        highest - lowest
    );
}

/// C#: `Pass1PhysicsImprovementsTests.Fluid_poured_into_tall_thin_walled_basin_has_zero_wall_or_floor_tunneling`
#[test]
fn fluid_poured_into_tall_thin_walled_basin_has_zero_wall_or_floor_tunneling() {
    let drops = 600;
    let (mut world, group) = basin(1200.0);
    pour(&mut world, group, STEP_240, drops, 100);

    let fluid = world.fluid_group(group).unwrap();
    assert_eq!(drops, fluid.len());
    let inside = fluid
        .particles()
        .iter()
        .filter(|d| d.position.x >= 405.0 && d.position.x <= 645.0 && d.position.y > -302.0)
        .count();
    assert_eq!(drops, inside);
}

fn run_small_basin() -> (Vec<Vec2>, bool, usize) {
    let mut world = world_with_gravity(Vec2::new(0.0, -GRAVITY));
    let ground = create(&mut world, BodyKind::Static, Vec2::ZERO);
    rect(
        &mut world,
        ground,
        Vec2::new(-400.0, -350.0),
        Vec2::new(800.0, 50.0),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(0.0, -300.0),
        Vec2::new(10.0, 160.0),
    );
    rect(
        &mut world,
        ground,
        Vec2::new(180.0, -300.0),
        Vec2::new(10.0, 160.0),
    );
    let group = world.create_fluid_particle_group(512);
    let fluid = world.fluid_group_mut(group).unwrap();
    fluid.set_radius(3.0);
    fluid.set_friction(1.0);
    fluid.set_max_life(0.0);
    fluid.set_max_age(1000.0);
    fluid.set_gravity(Vec2::new(0.0, -GRAVITY));
    let batch: Vec<ParticleState2D> = (0..120)
        .map(|i| drop_at(30.0 + (i % 15) as f32 * 8.0, -260.0 + (i / 15) as f32 * 7.0))
        .collect();
    fluid.add(&batch);
    step(&mut world, 180, STEP_120);
    let fluid = world.fluid_group(group).unwrap();
    (
        fluid.particles().iter().map(|p| p.position).collect(),
        fluid.last_step_used_dense_grid(),
        fluid.last_pair_count(),
    )
}

/// C#: `Pass6PhysicsAndCoreTests.Fluid_dense_grid_and_5_cell_stencil_are_deterministic_and_bounded`
#[test]
fn fluid_dense_grid_and_5_cell_stencil_are_deterministic_and_bounded() {
    let (a, dense, pairs) = run_small_basin();
    let (b, _, pairs_again) = run_small_basin();

    assert!(dense, "a bounded basin uses the flat grid");
    assert_eq!(120, a.len());
    assert!(pairs > 0, "the half stencil finds neighbour pairs");
    assert_eq!(a.len(), b.len());
    assert_eq!(pairs, pairs_again);
    for (i, (first, second)) in a.iter().zip(&b).enumerate() {
        assert_eq!(first, second, "particle {i} differs between runs");
        assert_in_range(first.x, 5.0, 185.0, "x");
        assert!(
            first.y > -302.0,
            "particle {i} fell below the floor: {}",
            first.y
        );
    }
}

/// C#: `Pass6PhysicsAndCoreTests.Fluid_unbounded_spread_falls_back_to_spatial_hash_without_dropping_pairs`
#[test]
fn fluid_unbounded_spread_falls_back_to_spatial_hash_without_dropping_pairs() {
    let mut world = world_with_gravity(Vec2::ZERO);
    let group = world.create_fluid_particle_group(16);
    let fluid = world.fluid_group_mut(group).unwrap();
    fluid.set_radius(3.0);
    fluid.set_max_age(1000.0);
    fluid.set_gravity(Vec2::ZERO);

    // Two that overlap near the origin and one far away, so the cells they span are too many
    fluid.add(&[
        drop_at(0.0, 0.0),
        drop_at(2.0, 0.0),
        drop_at(50000.0, 50000.0),
    ]);
    world.step(STEP_120);

    let fluid = world.fluid_group(group).unwrap();
    assert!(
        !fluid.last_step_used_dense_grid(),
        "too spread out for the flat grid"
    );
    assert!(
        fluid.last_pair_count() >= 1,
        "the hash still finds the near pair"
    );
    let apart = fluid.particles()[0]
        .position
        .distance(fluid.particles()[1].position);
    assert!(apart > 2.0, "the overlapping pair went apart, {apart}");
}

/// Guards `flow`: what is let go goes at the speed it was let go at, what falls shows it, and what
/// lies in a pool is not going anywhere as far as the drawing is concerned.
///
/// C#: the `Flow` summary of `PhysicsFluidParticleGroup` ("a pool lies as good as still, and what
/// falls into it does not", the spread of 1 being "about water, which never quite stops
/// stirring"). There is no C# test of its numbers. Still is taken as less than a tenth of a
/// diameter over the time `flow` averages (`FLOW_TIME`, 0.08 s), 7.5 units a second for a diameter
/// of 6.
///
/// The basin is 230 wide inside and a particle needs 6, so a row of 40 (240) cannot lie in one
/// layer and has to stand two high. Such a squeezed row is pressed on from both walls and by the
/// spread of the others and its particles keep being nudged and put back, at 20 or more units a
/// second (the same bookkeeping as in C#, where the nudge is not counted as speed and being put
/// back is). So the busiest particle of a row that fits (20, with room to spread) is held to the
/// speed the original asserted (30), and for the squeezed row the claim is about the pool as a
/// whole, the median particle.
#[test]
fn flow_is_the_averaged_speed_and_a_pool_lies_as_good_as_still() {
    const STILL: f32 = 6.0 * 0.1 / 0.08;
    for count in [20usize, 40] {
        let (mut world, group) = basin(160.0);
        let batch: Vec<ParticleState2D> = (0..count)
            .map(|i| {
                let mut p = drop_at(
                    470.0 + (i % 20) as f32 * 5.0,
                    -260.0 + (i / 20) as f32 * 5.0,
                );
                p.velocity = Vec2::new(30.0, 0.0);
                p
            })
            .collect();
        world.fluid_group_mut(group).unwrap().add(&batch);
        let fluid = world.fluid_group(group).unwrap();
        assert_eq!(fluid.len(), fluid.flow().len());
        assert!(fluid.flow().iter().all(|f| *f == Vec2::new(30.0, 0.0)));

        // Falling shows: after 0.15 s they are going down, and the average has caught up some
        step(&mut world, 18, STEP_120);
        let fluid = world.fluid_group(group).unwrap();
        let mut falling: Vec<f32> = fluid.flow().iter().map(|f| -f.y).collect();
        falling.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!(
            falling[falling.len() / 2] > 60.0,
            "what falls shows {} of flow",
            falling[falling.len() / 2]
        );

        step(&mut world, 480 - 18, STEP_120);
        let fluid = world.fluid_group(group).unwrap();
        assert_eq!(fluid.len(), fluid.flow().len());
        let mut speeds: Vec<f32> = fluid.flow().iter().map(|f| f.length()).collect();
        speeds.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = speeds[speeds.len() / 2];
        assert!(
            median < STILL,
            "{count} drops: a settled pool shows {median} of flow at the median"
        );
        if count == 20 {
            let busiest = speeds[speeds.len() - 1];
            assert!(busiest < 30.0, "a settled pool shows {busiest} of flow");
        }
    }
}
