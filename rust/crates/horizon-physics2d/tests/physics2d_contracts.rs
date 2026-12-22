use std::cell::Cell;
use std::rc::Rc;

use glam::Vec2;
use horizon_physics2d::{
    BodyKind, CharacterController2D, ColliderRole, ColliderShape, ParticleState2D, PhysicsWorld,
};

const STEP: f32 = 1.0 / 120.0;
const GRAVITY: f32 = 620.0;

#[test]
fn jump_gives_upward_speed_coyote_and_buffer_match_csharp_contract() {
    let mut world = PhysicsWorld::default();
    world.set_gravity(Vec2::new(0.0, -GRAVITY));

    let ground = world.create_body(BodyKind::Static, Vec2::ZERO);
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(Vec2::new(-500.0, -50.0), Vec2::new(1000.0, 50.0)),
            ColliderRole::Solid,
            "ground",
            false,
        )
        .unwrap();
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(Vec2::new(200.0, 0.0), Vec2::new(50.0, 200.0)),
            ColliderRole::Solid,
            "wall",
            false,
        )
        .unwrap();

    let mut hero = CharacterController2D::new(
        &mut world,
        Vec2::new(0.0, 0.0),
        Vec2::new(10.0, 10.0),
        false,
    );
    for _ in 0..10 {
        hero.update(&mut world, STEP);
        world.step(STEP);
    }
    assert!(hero.grounded);

    let jumps = Rc::new(Cell::new(0usize));
    let landings = Rc::new(Cell::new(0usize));
    let jumps_cb = jumps.clone();
    let landings_cb = landings.clone();
    hero.set_on_jumped(move || jumps_cb.set(jumps_cb.get() + 1));
    hero.set_on_landed(move |_| landings_cb.set(landings_cb.get() + 1));

    hero.jump();
    let mut highest = 0.0f32;
    for _ in 0..240 {
        hero.update(&mut world, STEP);
        world.step(STEP);
        let pos = world.body(hero.body).unwrap().position();
        highest = highest.max(pos.y);
    }

    let expected = hero.jump_speed * hero.jump_speed / (2.0 * GRAVITY);
    assert!(
        highest >= expected * 0.93 && highest <= expected * 1.02,
        "jump height {highest} expected ~{expected}"
    );
    assert_eq!(jumps.get(), 1, "expected one jump event");
    assert_eq!(landings.get(), 1, "expected one landing event");
    assert!(hero.grounded);
    let y = world.body(hero.body).unwrap().position().y;
    assert!(y >= 0.0 && y <= 0.06, "landed flush y={y}");
}

// Rust stress case. The original Pass1 grid pour is in physics2d_gaps/fluid.rs.
fn high_pour(mirror: bool, height: f32) -> f32 {
    const CENTER: f32 = 525.0;
    const RADIUS: f32 = 3.0;
    let mut world = PhysicsWorld::default();
    world.set_gravity(Vec2::new(0.0, -1200.0));

    let ground = world.create_body(BodyKind::Static, Vec2::ZERO);
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(Vec2::new(-800.0, -350.0), Vec2::new(1600.0, 50.0)),
            ColliderRole::Solid,
            "floor",
            false,
        )
        .unwrap();
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(Vec2::new(400.0, -300.0), Vec2::new(10.0, height)),
            ColliderRole::Solid,
            "lwall",
            false,
        )
        .unwrap();
    world
        .add_collider(
            ground,
            ColliderShape::rectangle(Vec2::new(640.0, -300.0), Vec2::new(10.0, height)),
            ColliderRole::Solid,
            "rwall",
            false,
        )
        .unwrap();

    let fluid = world.create_fluid_particle_group(2048);
    {
        let g = world.fluid_group_mut(fluid).unwrap();
        g.set_radius(RADIUS);
        g.set_friction(1.0);
        g.set_max_life(0.0);
        g.set_max_age(1000.0);
        g.set_gravity(Vec2::new(0.0, -1200.0));
    }

    let mut spawned = 0usize;
    let mut batch = Vec::with_capacity(100);
    // Use the low bits of the age multiplier (life exceeds 999 s) as a
    // stable tag across swap-removal of particles falling off the map.
    let mut entered = [false; 601];
    let mut previous: [Option<Vec2>; 601] = [None; 601];
    let rim = -300.0 + height;
    for frame in 0..880 {
        let before = spawned;
        if frame % 4 == 0 && spawned < 600 {
            batch.clear();
            for i in 0..10 {
                spawned += 1;
                let j = (spawned * 17 + i * 31) % 1000;
                let x = 520.0 + ((j as f32 / 1000.0) - 0.5) * 36.0;
                let x = if mirror { 2.0 * CENTER - x } else { x };
                let y = 180.0 + ((frame * 13 + i * 7) % 40) as f32;
                let mut drop = ParticleState2D::new(Vec2::new(x, y), Vec2::ZERO);
                drop.rate = f32::from_bits(1.0_f32.to_bits() + spawned as u32);
                batch.push(drop);
            }
            world.fluid_group_mut(fluid).unwrap().add(&batch);
        }
        world.step(STEP);
        let ps = world.fluid_group(fluid).unwrap().particles();
        let mut current = [None; 601];
        for p in ps {
            let id = (p.rate.to_bits() - 1.0_f32.to_bits()) as usize;
            assert!((1..=spawned).contains(&id));
            assert!(current[id].replace(p.position).is_none(), "duplicate {id}");
            let Vec2 { x, y } = p.position;
            if (410.0..640.0).contains(&x) && y < rim {
                entered[id] = true;
            }
            if entered[id] {
                assert!(
                    (410.0..640.0).contains(&x) && y >= -300.0,
                    "drop {id} escaped at frame {frame}, {:?}",
                    p.position
                );
            }
            assert!(
                y >= -300.0 || !(-800.0..800.0).contains(&x),
                "drop {id} below floor at {:?}",
                p.position
            );
        }
        for id in before + 1..=spawned {
            assert!(current[id].is_some(), "drop {id} never entered simulation");
        }
        for (id, old) in previous.iter().enumerate() {
            if let Some(Vec2 { x, y }) = old
                && current[id].is_none()
            {
                assert!(
                    !entered[id] && x.abs() >= 800.0 && *y < -350.0 - 64.0,
                    "unexplained loss of {id} at {old:?}"
                );
            }
        }
        previous = current;
    }

    let g = world.fluid_group(fluid).unwrap();
    let particles = g.particles();
    assert!(
        particles.len() >= 500,
        "fluid particles leaked/lost: {}",
        particles.len()
    );
    let inside: Vec<_> = particles
        .iter()
        .copied()
        .filter(|p| p.position.x > 415.0 && p.position.x < 635.0 && p.position.y > -300.0)
        .collect();
    assert!(
        inside.len() >= 450,
        "not enough particles in basin: {}",
        inside.len()
    );
    // Compare the free surface at different x positions. The difference between
    // the top and bottom of the *whole* pour would measure fluid depth.
    const BINS: usize = 10;
    let mut columns: [Vec<f32>; BINS] = std::array::from_fn(|_| Vec::new());
    let mut offset = 0.0;
    for p in particles {
        let Vec2 { x, y } = p.position;
        assert!(x.is_finite() && y.is_finite());
        if (410.0..640.0).contains(&x) && y > -300.0 {
            let index = ((x - 410.0) / 23.0) as usize;
            columns[index].push(y);
            offset += x - CENTER;
        }
    }
    let retained: usize = columns.iter().map(Vec::len).sum();

    let mut surface = [0.0; BINS];
    for (i, column) in columns.iter_mut().enumerate() {
        // A 23 px strip spans almost four diameters. Average three top
        // centers to suppress single-particle packing noise at each crest.
        assert!(
            column.len() >= 3,
            "unfilled strip {i}, count {}",
            column.len()
        );
        column.sort_unstable_by(f32::total_cmp);
        assert!(
            column[0] <= -300.0 + 2.0 * RADIUS,
            "no floor layer in strip {i}, lowest {}",
            column[0]
        );
        surface[i] = column.iter().rev().take(3).sum::<f32>() / 3.0;
    }
    let low = surface.iter().copied().fold(f32::INFINITY, f32::min);
    let high = surface.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert_eq!(retained, entered.iter().filter(|&&inside| inside).count());
    if rim > 219.0 {
        assert_eq!(retained, 600, "enclosed pour lost mass");
    }
    // Allow less than two particle layers of crest variation. A collapsed
    // sheet must also fail even if its top happens to be perfectly flat.
    assert!(high - low < 10.0, "uneven surface {surface:?}");
    assert!(low > -300.0 + 20.0, "shallow surface {surface:?}");
    offset / retained as f32
}

#[test]
fn high_pour_retains_mass_and_levels_across_the_basin() {
    assert!(
        high_pour(false, 160.0).abs() < 6.0,
        "mass shifted by a diameter"
    );
}

#[test]
fn mirrored_high_pour_has_no_systematic_lateral_drift() {
    let right = high_pour(true, 160.0);
    let left = high_pour(false, 160.0);
    // Opposite inputs should cancel to within one radius of common drift.
    assert!(
        (left + right).abs() < 6.0,
        "centroid offsets {left}, {right}"
    );
    assert!(right.abs() < 6.0, "mirrored centroid offset {right}");
}

#[test]
fn high_pour_with_walls_above_the_emitter_retains_every_drop() {
    for mirror in [false, true] {
        assert!(high_pour(mirror, 600.0).abs() < 6.0);
    }
}
